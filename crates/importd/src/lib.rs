//! The `import` service: files from a USB drive, a share or a folder, into the
//! database as typed documents (see [`protocol::import`] for the methods).
//!
//! Browsing opens the source (mounting a drive or share read-only), lists one
//! folder and closes it
//! again. An import opens the source, finds every file under the chosen paths
//! ([`source::walk`]), and then, in the background, makes a document of each one
//! it knows how to: a `TextDocument` for text, an `Image` (its bytes stored as a
//! blob) for a picture, a `Track` for music (its tags read by [`audio`], its
//! cover art stored as a blob of its own, shared by tracks with the same picture),
//! a `Document` for a PDF (its bytes and a thumbnail as blobs) with a
//! `DocumentText` for each page that has text, a `Writing` for a Word file (what it says,
//! as Writer keeps it, and its pictures as blobs), a `Spreadsheet` for an Excel file, a `Video` for a video (its size,
//! length and a poster frame from videod). Each file's SHA-256 goes in its document's `source`, so a
//! file imported before is found and skipped, and a blob already stored isn't sent
//! again. A file that can't be read or stored fails alone; the import carries on.
//! Every document one import makes goes in one change set (the first one's), so
//! `undo` takes the whole import back in one step.
//! The drive or share stays mounted until the import ends. Drives are found and
//! mounted by the `drives` crate, which backupd shares.
//!
//! A picture's `Image` gets what its EXIF says ([`photo`]) and, for a JPEG or
//! PNG, a thumbnail ([`thumb`]) stored as a blob of its own; a small picture's
//! `thumb` is its own blob ([`thumb::small_enough`]). `refresh` does the
//! same for pictures imported before, from their stored blobs, in one change set.
//!
//! importd runs as root (mounting needs it), so it never decodes a file itself:
//! music tags, pictures, PDFs, Word and Excel files are read by `import-reader`, sandboxed, from
//! descriptors importd opens ([`reader`]); videos by videod, which plays them
//! anyway. Files are opened with openat2, so no
//! symbolic link on the share can lead importd anywhere else.

pub mod audio;
pub mod convert;
pub mod covers;
pub mod heif;
pub mod kinds;
pub mod photo;
pub mod reader;
pub mod room;
pub mod smb;
pub mod source;
pub mod thumb;

use std::collections::{BTreeSet, HashMap};
use std::io::{Read, Seek, SeekFrom};
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bus_client::{CallError, Client, Incoming};
use mdns::browse::{Browse, SMB, browse};
use protocol::BusError;
use protocol::bus::{Sender, code as bus_code};
use protocol::db::{self, BlobInfo, Doc, DocsResult, HistoryResult, UndoParams};
use protocol::import::{
    BrowseParams, BrowseResult, Computer, ComputersResult, CopiedFile, DeleteTextParams, DrivesResult, Entry,
    FindCoversParams, FindCoversResult, FoundCover, ImportParams, ImportStatus, Kind, Login, LoginParams,
    LoginsResult, LogoutParams, MAX_COPY_FILE_BYTES, MAX_COVER_SEARCH, MAX_ERRORS, MAX_IMPORT_FILE_BYTES,
    MAX_OPEN_FILE_BYTES, MAX_READ_TEXT_BYTES, MAX_TEXT_BYTES, OpenFileParams, OpenPathParams, OpenResult,
    Origin, RemoteShare, SOURCE_FIELD, SaveCsvParams, SaveExcelParams, SavePdfParams, SaveTextParams,
    SaveWordParams, SavedCapture, SavedCsv, SavedExcel, SavedPdf, SavedWord, SharesParams, SharesResult,
    Source, TextFile, UsbDrive, code, method,
};
use protocol::progress::{CountingReader, Progress, Reporter};
use protocol::secrets;
use protocol::session;
use protocol::video::{self, ProbeResult};
use serde::de::DeserializeOwned;
use serde_json::Map;
use serde_json::{Value, json};

use bus_client::service::{error, parse, to_value};
use kinds::{any_text, image_type, is_pdf, stem, text_format, video_type};
use reader::{Ask, PhotoFound, Reader};
use source::{File, Opened, Share};

/// How long connecting to a computer to list its shares may take, and then
/// each read or write on that connection.
const SHARES_CONNECT: Duration = Duration::from_secs(5);
const SHARES_IO: Duration = Duration::from_secs(10);

/// How long dbd gets to store a large blob.
const BLOB_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// How long videod may take to read a video and decode its poster frame.
const PROBE_TIMEOUT: Duration = Duration::from_secs(60);

/// How long a cover found for `find_covers` is kept unless it's picked.
const FOUND_COVER_MS: i64 = 24 * 60 * 60 * 1000;

/// What importd needs to know.
#[derive(Debug, Clone)]
pub struct Config {
    /// Where shares are mounted while in use: `/run/moxon/import`.
    pub mounts: PathBuf,
    /// Where USB drives are found, and mounted while in use (block devices,
    /// mounted under `mounts` too; or a folder standing in for one, in tests).
    pub drives: drives::Drives,
    /// The folder on this machine that `dir` sources may be in, if any (for
    /// development and tests; none on the device).
    pub dir_root: Option<PathBuf>,
    /// The `import-reader` program, which reads music and pictures for importd.
    pub reader: PathBuf,
    /// The time zone a photo's time is in when it doesn't say: the device's.
    pub zone: photo::Zone,
    /// Where album covers are looked up ([`covers::ITUNES`]), or None not to.
    pub covers: Option<String>,
    /// Where covers a person asks for are looked for besides, if `covers` is set.
    pub archive: Option<covers::Archive>,
    /// How long to wait between two lookups, so as not to ask too often.
    pub cover_pause: Duration,
}

struct Service {
    bus: Client,
    config: Config,
    /// What the running (or last) import is doing; `watch` follows it.
    status: tokio::sync::watch::Sender<ImportStatus>,
    /// The `watch` and `find_covers` streams open, by request id.
    watchers: Mutex<std::collections::HashMap<u64, tokio::task::AbortHandle>>,
    /// Numbers mount points, so a browse and an import can mount at once.
    mounts: AtomicU64,
    /// Held while a saved file's document is made or replaced.
    saving_file: tokio::sync::Mutex<()>,
    /// Reads music and pictures; started per import (one runs at a time).
    reader: Arc<Mutex<Reader>>,
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// Who may read a file without importing it, and write one: the Passwords app, and tools.
fn may_use_text_files(from: Option<&Sender>) -> bool {
    match from {
        Some(Sender::App { app, .. }) => app == protocol::passwords::APP,
        Some(Sender::Conn(_)) => true,
        _ => false,
    }
}

/// The apps that are here for one thing, and the methods each may call: nothing else is for them.
const LIMITED: [(&str, &[&str]); 3] = [
    (protocol::import::SHEETS_APP, &[method::SAVE_CSV, method::SAVE_EXCEL]),
    (protocol::import::WRITER_APP, &[method::SAVE_WORD]),
    (
        protocol::import::MAIL_APP,
        &[
            method::DRIVES,
            method::COMPUTERS,
            method::LOGINS,
            method::SHARES,
            method::BROWSE,
            method::COPY_FILE,
        ],
    ),
];

/// The methods that make a file of a document, each for the one app in [`LIMITED`] with it.
const SAVING: [&str; 3] = [method::SAVE_CSV, method::SAVE_EXCEL, method::SAVE_WORD];

/// Whether `from` may call `method`, as far as [`LIMITED`] goes. Tools may call them all.
fn may_call(from: Option<&Sender>, method: &str) -> bool {
    match from {
        Some(Sender::App { app, .. }) => match LIMITED.iter().find(|l| l.0 == app) {
            Some((_, own)) => own.contains(&method),
            None => !SAVING.contains(&method),
        },
        Some(Sender::Conn(_)) => true,
        _ => !SAVING.contains(&method),
    }
}

/// Who may have a PDF saved: printd, once the user has said so in the print dialog.
fn may_save_pdfs(from: Option<&Sender>) -> bool {
    matches!(from, Some(Sender::Service(name)) if name == protocol::print::SERVICE)
}

/// Who may have a picture of the screen saved: the compositor, which took it.
fn may_save_captures(from: Option<&Sender>) -> bool {
    matches!(from, Some(Sender::Service(name)) if name == protocol::scene::SERVICE)
}

/// Who may send files to import: backupd, with those the user sent from another
/// computer.
fn may_import_files(from: Option<&Sender>) -> bool {
    matches!(from, Some(Sender::Service(name)) if name == protocol::backup::SERVICE)
}

/// The secret a share's password is kept as.
fn secret_name(host: &str, user: &str) -> String {
    format!("smb:{user}@{host}")
}

/// The computer and user a secret named by [`secret_name`] is for. The user is
/// up to the last `@` before the host (an account name may hold one; a host
/// can't).
fn login_of(name: &str) -> Option<Login> {
    let (user, host) = name.strip_prefix("smb:")?.rsplit_once('@')?;
    (!user.is_empty() && !host.is_empty()).then(|| Login { host: host.to_owned(), user: user.to_owned() })
}

impl Service {
    async fn call(self: &Arc<Self>, method: &str, params: Value) -> Result<Value, BusError> {
        match method {
            method::DRIVES => {
                let drives = self.config.drives.clone();
                let volumes = tokio::task::spawn_blocking(move || drives.list())
                    .await
                    .map_err(|e| error(code::UNREACHABLE, e.to_string()))?;
                Ok(to_value(DrivesResult { drives: listed(volumes) }))
            }
            method::COMPUTERS => {
                let ask = Browse { services: &[SMB], txt: false, wait: Duration::from_millis(1500) };
                let found = tokio::task::spawn_blocking(move || browse(ask))
                    .await
                    .map_err(|e| error(code::UNREACHABLE, e.to_string()))?
                    .map_err(|e| error(code::UNREACHABLE, format!("looking on the network: {e}")))?;
                let computers = found
                    .into_iter()
                    .map(|f| Computer {
                        name: f.name,
                        host: f.host,
                        port: f.port,
                        address: f.address.map(|a| a.to_string()),
                    })
                    .collect();
                Ok(to_value(ComputersResult { computers }))
            }
            method::SHARES => {
                let p: SharesParams = parse(params)?;
                let password = match &p.password {
                    Some(pw) => pw.clone(),
                    None => self.kept_password(&p.host, &p.user).await?,
                };
                let login = reader::ShareLogin { host: p.host.clone(), user: p.user.clone(), password };
                let (port, reader) = (p.port.unwrap_or(445), self.reader.clone());
                let shares = tokio::task::spawn_blocking(move || {
                    let stream = connect(&login.host, port)?;
                    reader.lock().expect("reader").shares(&stream, &login)
                })
                .await
                .map_err(|e| error(code::UNREACHABLE, e.to_string()))?
                .map_err(|e| error(code::UNREACHABLE, e))?;
                if let Some(pw) = p.password {
                    let put = json!({"name": secret_name(&p.host, &p.user), "value": pw});
                    self.ask(secrets::SERVICE, secrets::method::PUT, put).await?;
                }
                let shares = shares
                    .into_iter()
                    .map(|s| RemoteShare { name: s.name, comment: Some(s.comment).filter(|c| !c.is_empty()) })
                    .collect();
                Ok(to_value(SharesResult { shares }))
            }
            method::LOGIN => {
                let p: LoginParams = parse(params)?;
                let put = json!({"name": secret_name(&p.host, &p.user), "value": p.password});
                self.ask(secrets::SERVICE, secrets::method::PUT, put).await?;
                Ok(Value::Null)
            }
            method::LOGINS => {
                let v = self.ask(secrets::SERVICE, secrets::method::LIST, Value::Null).await?;
                let names: secrets::ListResult = serde_json::from_value(v)
                    .map_err(|e| error(code::UNREACHABLE, format!("secrets answered oddly: {e}")))?;
                let mut logins: Vec<Login> = names.names.iter().filter_map(|n| login_of(n)).collect();
                logins.sort_by(|a, b| (&a.host, &a.user).cmp(&(&b.host, &b.user)));
                Ok(to_value(LoginsResult { logins }))
            }
            method::LOGOUT => {
                let p: LogoutParams = parse(params)?;
                let delete = json!({"name": secret_name(&p.host, &p.user)});
                self.ask(secrets::SERVICE, secrets::method::DELETE, delete).await?;
                Ok(Value::Null)
            }
            method::BROWSE => {
                let p: BrowseParams = parse(params)?;
                let opened = self.open(&p.source).await?;
                let mut entries = tokio::task::spawn_blocking(move || {
                    let dir = opened.resolve(&p.path).map_err(|e| error(bus_code::BAD_REQUEST, e))?;
                    source::list(&dir).map_err(|e| error(code::NOT_FOUND, format!("{}: {e}", p.path)))
                })
                .await
                .map_err(|e| error(code::UNREACHABLE, e.to_string()))??;
                // The folder is worth showing without the marks.
                if let Err(e) = self.mark_imported(&mut entries).await {
                    log::warn!("importd: finding what's imported already: {e}");
                }
                Ok(to_value(BrowseResult { entries }))
            }
            method::IMPORT => self.start(parse(params)?).await.map(to_value),
            method::OPEN => {
                let p: OpenPathParams = parse(params)?;
                let from = p.source.name();
                self.claim(Some(from.clone()))?;
                let doc = match self.open(&p.source).await {
                    Ok(opened) => self.import_to_open(opened, &from, &p.path).await,
                    Err(e) => Err(e),
                };
                self.open_doc(doc).await.map(to_value)
            }
            method::COPY_FILE => {
                let p: OpenPathParams = parse(params)?;
                let opened = self.open(&p.source).await?;
                let path = p.path.clone();
                // The source stays open (a share mounted) till the blob is read.
                let (file, _opened) = tokio::task::spawn_blocking(move || {
                    let file = opened.open(&path);
                    file.map(|f| (f, opened))
                })
                .await
                .map_err(|e| error(code::UNREACHABLE, e.to_string()))?
                .map_err(|e| error(code::NOT_FOUND, format!("{}: {e}", p.path)))?;
                let size = file.metadata().map_err(|e| error(code::UNREACHABLE, e.to_string()))?.len();
                if size > MAX_COPY_FILE_BYTES {
                    let mb = MAX_COPY_FILE_BYTES / 1_000_000;
                    return Err(error(bus_code::BAD_REQUEST, format!("{} is over {mb} MB", p.path)));
                }
                let blob = self.put_any_blob(file.into()).await.map_err(|e| error(code::UNREACHABLE, e))?;
                let name = p.path.rsplit('/').next().unwrap_or(&p.path).to_owned();
                let mime = protocol::import::mime_of(&name).to_owned();
                Ok(to_value(CopiedFile { name, mime, size, blob }))
            }
            method::READ_TEXT => {
                let p: OpenPathParams = parse(params)?;
                let opened = self.open(&p.source).await?;
                let text = tokio::task::spawn_blocking(move || {
                    let file = opened
                        .open(&p.path)
                        .map_err(|e| error(code::NOT_FOUND, format!("{}: {e}", p.path)))?;
                    let mut bytes = Vec::new();
                    file.take(MAX_READ_TEXT_BYTES + 1)
                        .read_to_end(&mut bytes)
                        .map_err(|e| error(code::UNREACHABLE, format!("{}: {e}", p.path)))?;
                    if bytes.len() as u64 > MAX_READ_TEXT_BYTES {
                        let mb = MAX_READ_TEXT_BYTES / 1_000_000;
                        return Err(error(bus_code::BAD_REQUEST, format!("{} is over {mb} MB", p.path)));
                    }
                    String::from_utf8(bytes)
                        .map_err(|_| error(bus_code::BAD_REQUEST, format!("{} isn't a text file", p.path)))
                })
                .await
                .map_err(|e| error(code::UNREACHABLE, e.to_string()))??;
                Ok(to_value(TextFile { text }))
            }
            method::SAVE_TEXT => {
                let p: SaveTextParams = parse(params)?;
                let drive = self.mount(&p.serial, drives::Access::ReadWrite).await?;
                self.on_drive(move || source::save_new(&drive.path, &p.name, p.text.as_bytes())).await
            }
            method::DELETE_TEXT => {
                let p: DeleteTextParams = parse(params)?;
                let drive = self.mount(&p.serial, drives::Access::ReadWrite).await?;
                self.on_drive(move || source::delete_export(&drive.path, &p.path)).await
            }
            method::UNDO => {
                // Apps may only undo their own change sets; an import's are importd's.
                let p: UndoParams = parse(params)?;
                let v = self.ask(db::SERVICE, db::method::UNDO, json!({"change_set": p.change_set})).await?;
                Ok(v)
            }
            method::STATUS => Ok(to_value(self.status.borrow().clone())),
            method::SAVE_CSV => {
                self.save_csv(parse(params)?).await.map(to_value).map_err(|e| error(code::UNREACHABLE, e))
            }
            method::SAVE_EXCEL => {
                self.save_excel(parse(params)?).await.map(to_value).map_err(|e| error(code::UNREACHABLE, e))
            }
            method::SAVE_WORD => {
                self.save_word(parse(params)?).await.map(to_value).map_err(|e| error(code::UNREACHABLE, e))
            }
            method::REFRESH => self.refresh().await.map(to_value),
            other => Err(error(bus_code::BAD_REQUEST, format!("import has no method {other:?}"))),
        }
    }

    /// Mount the USB drive with this `serial`, until the result is dropped.
    async fn mount(&self, serial: &str, access: drives::Access) -> Result<drives::Mounted, BusError> {
        let (drives, serial) = (self.config.drives.clone(), serial.to_owned());
        tokio::task::spawn_blocking(move || {
            let Some(volume) = drives.list().into_iter().find(|v| v.serial == serial) else {
                return Err(error(code::NOT_FOUND, format!("no drive {serial} is plugged in")));
            };
            drives.mount(&volume.dev, access).map_err(|e| error(code::UNREACHABLE, e))
        })
        .await
        .map_err(|e| error(code::UNREACHABLE, e.to_string()))?
    }

    /// Change something on a drive `work` holds, off this thread.
    async fn on_drive(
        &self,
        work: impl FnOnce() -> Result<(), String> + Send + 'static,
    ) -> Result<Value, BusError> {
        tokio::task::spawn_blocking(work)
            .await
            .map_err(|e| error(code::UNREACHABLE, e.to_string()))?
            .map(|()| Value::Null)
            .map_err(|e| error(code::UNREACHABLE, e))
    }

    /// Open `source`: mount a drive or a share (with its kept password)
    /// read-only, or check a folder.
    async fn open(&self, source: &Source) -> Result<Opened, BusError> {
        match source {
            Source::Drive { serial } => self.mount(serial, drives::Access::ReadOnly).await.map(Opened::drive),
            Source::Dir { path } => {
                Opened::dir(path, self.config.dir_root.as_deref()).map_err(|e| error(code::NOT_FOUND, e))
            }
            Source::Share { host, share, user, port } => {
                let password = self.kept_password(host, user).await?;
                let n = self.mounts.fetch_add(1, Ordering::Relaxed);
                let at = self.config.mounts.join(format!("{}-{n}", std::process::id()));
                let share = Share {
                    host: host.clone(),
                    share: share.clone(),
                    user: user.clone(),
                    port: port.unwrap_or(445),
                };
                tokio::task::spawn_blocking(move || Opened::share(&share, &password, at))
                    .await
                    .map_err(|e| error(code::UNREACHABLE, e.to_string()))?
                    .map_err(|e| error(code::UNREACHABLE, e))
            }
        }
    }

    /// Set [`Entry::imported`] on the files a document was made of already: one
    /// whose source has the same file name and size, wherever it came from.
    async fn mark_imported(&self, entries: &mut [Entry]) -> Result<(), String> {
        const PAGE: usize = 1000;
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, e) in entries.iter().enumerate() {
            by_name.entry(e.name.clone()).or_default().push(i);
        }
        let types: BTreeSet<&str> = entries.iter().filter_map(|e| doc_type(e.kind)).collect();
        for doc_type in types {
            let mut offset = 0;
            loop {
                let query = json!({
                    "type": doc_type,
                    "where": {format!("{SOURCE_FIELD}.hash"): {"$exists": true}},
                    "fields": [SOURCE_FIELD],
                    "limit": PAGE,
                    "offset": offset,
                });
                let page: DocsResult = self.db(db::method::QUERY, query).await?;
                let n = page.docs.len();
                offset += n;
                for doc in page.docs {
                    let Some(origin) = doc.data.get(SOURCE_FIELD) else { continue };
                    let Ok(origin) = serde_json::from_value::<Origin>(origin.clone()) else { continue };
                    let name = origin.path.rsplit('/').next().unwrap_or(&origin.path);
                    let Some(named) = by_name.get(name) else { continue };
                    if named.iter().all(|&i| entries[i].imported) {
                        continue;
                    }
                    // An older document doesn't say its file's size, but the file is
                    // its blob (a text's isn't kept, so that stays unmarked).
                    let size = match origin.size {
                        Some(s) => Some(s),
                        None => self
                            .db::<BlobInfo>(db::method::BLOB_INFO, json!({"hash": origin.hash}))
                            .await
                            .ok()
                            .map(|b| b.size),
                    };
                    for &i in named {
                        entries[i].imported |= size == Some(entries[i].size);
                    }
                }
                if n < PAGE {
                    break;
                }
            }
        }
        Ok(())
    }

    /// The password kept for `user` on `host` (by `login`, or a `shares` that worked).
    async fn kept_password(&self, host: &str, user: &str) -> Result<String, BusError> {
        let get = json!({"name": secret_name(host, user)});
        match self.ask(secrets::SERVICE, secrets::method::GET, get).await {
            Ok(v) => Ok(v["value"].as_str().unwrap_or_default().to_owned()),
            Err(e) if e.code == "not_found" => {
                Err(error(code::UNREACHABLE, format!("no password for {user} on {host}: log in first")))
            }
            Err(e) => Err(e),
        }
    }

    /// Start importing: find the files now, import them in the background.
    async fn start(self: &Arc<Self>, p: ImportParams) -> Result<ImportStatus, BusError> {
        self.claim(Some(p.source.name()))?;
        let found = async {
            let opened = self.open(&p.source).await?;
            let paths = p.paths.clone();
            tokio::task::spawn_blocking(move || source::walk(&opened, &paths).map(|files| (opened, files)))
                .await
                .map_err(|e| error(code::UNREACHABLE, e.to_string()))?
                .map_err(|e| error(code::NOT_FOUND, e))
        }
        .await;
        let (opened, mut files) = match found {
            Ok(f) => f,
            Err(e) => {
                self.update(|s| s.running = false);
                return Err(e);
            }
        };
        // A table is only opened: one in a folder may be a file of passwords.
        files.iter_mut().filter(|f| f.kind == Kind::Table).for_each(|f| f.kind = Kind::Other);
        // Not onto a disk it would fill.
        if let Some(why) = room::refusal_here(files.iter().map(|f| f.size).sum()) {
            self.update(|s| s.running = false);
            return Err(error(code::NO_ROOM, why));
        }
        self.update(|s| {
            s.total = files.len() as u64;
            s.progress = Some(Progress::items(0, Some(s.total)));
        });
        let status = self.status.borrow().clone();
        let (this, from) = (self.clone(), p.source.name());
        tokio::spawn(async move {
            log::info!("importd: importing {} files from {from}", files.len());
            let mut set = None;
            let music = files.iter().any(|f| f.kind == Kind::Audio);
            // The next file is read while this one is stored: reading waits for the
            // network and storing for the disk, so together they take less time.
            let mut ahead: Option<Reading> = None;
            for (i, file) in files.iter().enumerate() {
                this.begin(&file.path);
                let reading = ahead.take().unwrap_or_else(|| this.read_whole(&opened, file));
                reading.shown.store(true, Ordering::Relaxed);
                let read = reading.task.await.unwrap_or_else(|e| Err(e.to_string()));
                ahead = files
                    .get(i + 1)
                    .filter(|next| reads_ahead(file, next))
                    .map(|next| this.read_whole(&opened, next));
                let outcome = match read {
                    Ok(read) => this.import_one(&opened, &from, file, read, &mut set).await,
                    Err(e) => Err(e),
                };
                if set.is_some() {
                    this.update(|s| s.change_set = set);
                }
                this.count(&file.path, outcome);
            }
            drop(opened); // unmounts a share
            // A fresh reader for the next import: nothing a file did carries over.
            let reader = this.reader.clone();
            let _ = tokio::task::spawn_blocking(move || reader.lock().expect("reader").stop()).await;
            if music {
                this.fill_covers().await;
            }
            this.update(|s| {
                s.running = false;
                s.current = None;
                log::info!(
                    "importd: done: {} imported, {} already there, {} failed, {} not imported",
                    s.imported,
                    s.skipped,
                    s.failed,
                    s.ignored
                );
            });
        });
        Ok(status)
    }

    /// `open_file` and `import_file`: import file `fd` of at most `max` bytes, sent
    /// by another service, as `p.name` from `p.from`; its document's id. It's copied
    /// into a folder of importd's own first, so it's read as a file from a source is.
    async fn import_sent(&self, p: OpenFileParams, fd: OwnedFd, max: u64) -> Result<String, BusError> {
        let name = file_name(&p.name);
        if p.from.trim().is_empty() || p.from.len() > 255 {
            return Err(error(bus_code::BAD_REQUEST, "`from` names where the file came from"));
        }
        self.claim(Some(p.from.clone()))?;
        let n = self.mounts.fetch_add(1, Ordering::Relaxed);
        let dir = self.config.mounts.join(format!("open-{}-{n}", std::process::id()));
        let copied = tokio::task::spawn_blocking({
            let (dir, name) = (dir.clone(), name.clone());
            move || copy_in(fd, &dir, &name, max)
        })
        .await
        .map_err(|e| error(code::UNREACHABLE, e.to_string()))
        .and_then(|r| r.map_err(|e| error(bus_code::BAD_REQUEST, e)));
        match copied {
            Ok(()) => self.import_to_open(Opened::scratch(dir), &p.from, &name).await,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dir);
                self.update(|s| s.running = false);
                Err(e)
            }
        }
    }

    /// Import file `path` of `opened` (from `from`) as an import of one file
    /// would, unless a document of its contents is there already: that
    /// document's id. Ends the import [`Service::claim`] began.
    async fn import_to_open(&self, opened: Opened, from: &str, path: &str) -> Result<String, BusError> {
        let found = async {
            let one = vec![path.to_owned()];
            let root = opened.root.clone();
            let files = tokio::task::spawn_blocking(move || source::walk_in(&root, &one))
                .await
                .map_err(|e| error(code::UNREACHABLE, e.to_string()))?
                .map_err(|e| error(code::NOT_FOUND, e))?;
            // A file, not a folder holding one.
            let [file] =
                &files[..].iter().filter(|f| f.path == path.trim_matches('/')).collect::<Vec<_>>()[..]
            else {
                return Err(error(bus_code::BAD_REQUEST, format!("{path} isn't a file")));
            };
            let Some(doc_type) = doc_type(file.kind) else {
                return Err(error(
                    bus_code::BAD_REQUEST,
                    format!("{path} isn't a kind of file that's imported"),
                ));
            };
            self.update(|s| {
                s.total = 1;
                s.progress = Some(Progress::items(0, Some(1)));
            });
            self.begin(&file.path);
            let reading = self.read_whole(&opened, file);
            reading.shown.store(true, Ordering::Relaxed);
            let read = reading.task.await.unwrap_or_else(|e| Err(e.to_string()));
            let hash = read.as_ref().map(|r| r.hash.clone()).unwrap_or_default();
            let mut set = None;
            let outcome = match read {
                Ok(read) => self.import_one(&opened, from, file, read, &mut set).await,
                Err(e) => Err(e),
            };
            self.update(|s| s.change_set = set);
            let failed = outcome.as_ref().err().cloned();
            self.count(&file.path, outcome);
            if let Some(e) = failed {
                return Err(error(code::UNREACHABLE, format!("{path}: {e}")));
            }
            let existing: DocsResult = self
                .db(
                    db::method::QUERY,
                    json!({"type": doc_type, "where": {format!("{SOURCE_FIELD}.hash"): hash}, "limit": 1}),
                )
                .await
                .map_err(|e| error(code::UNREACHABLE, e))?;
            existing
                .docs
                .into_iter()
                .next()
                .map(|d| d.id)
                .ok_or_else(|| error(code::NOT_FOUND, "its document went"))
        }
        .await;
        drop(opened);
        let reader = self.reader.clone();
        let _ = tokio::task::spawn_blocking(move || reader.lock().expect("reader").stop()).await;
        self.update(|s| {
            s.running = false;
            s.current = None;
        });
        found
    }

    /// Ask session to open document `doc` (if there is one) in the app for its
    /// type, which is granted only it.
    async fn open_doc(&self, doc: Result<String, BusError>) -> Result<OpenResult, BusError> {
        let doc = doc?;
        self.ask(session::SERVICE, session::method::OPEN, json!({"doc": doc})).await?;
        Ok(OpenResult { doc })
    }

    fn update(&self, f: impl FnOnce(&mut ImportStatus)) {
        self.status.send_modify(f);
    }

    /// Start on `what`, a file (or picture): it's what the progress says now.
    fn begin(&self, what: &str) {
        let name = what.rsplit('/').next().unwrap_or(what).to_owned();
        self.update(|s| {
            s.current = Some(what.to_owned());
            s.progress = Some(Progress::items(s.done, Some(s.total)).with_step(name));
        });
    }

    /// Mark an import (from `source`) or a refresh as running, unless one is.
    fn claim(&self, source: Option<String>) -> Result<(), BusError> {
        let mut claimed = false;
        self.status.send_if_modified(|s| {
            if s.running {
                return false;
            }
            *s = ImportStatus { running: true, source, ..ImportStatus::default() };
            claimed = true;
            true
        });
        if !claimed {
            return Err(error(code::BUSY, "an import is already running"));
        }
        Ok(())
    }

    /// Count what happened to one file (or picture) of an import (or refresh).
    fn count(&self, what: &str, outcome: Result<Outcome, String>) {
        self.update(|s| {
            s.done += 1;
            s.progress = Some(Progress::items(s.done, Some(s.total)));
            match outcome {
                Ok(Outcome::Imported) => s.imported += 1,
                Ok(Outcome::Skipped) => s.skipped += 1,
                Ok(Outcome::Ignored) => s.ignored += 1,
                Err(e) => {
                    s.failed += 1;
                    s.errors.push(format!("{what}: {e}"));
                    if s.errors.len() > MAX_ERRORS {
                        s.errors.remove(0);
                    }
                }
            }
        });
    }

    /// Start a refresh: find the pictures without a `thumb` or `taken` now, read
    /// them again in the background; then look up covers for music without.
    async fn refresh(self: &Arc<Self>) -> Result<ImportStatus, BusError> {
        self.claim(None)?;
        let images = match self.stale_images().await {
            Ok(i) => i,
            Err(e) => {
                self.update(|s| s.running = false);
                return Err(error(code::UNREACHABLE, e));
            }
        };
        self.update(|s| {
            s.total = images.len() as u64;
            s.progress = Some(Progress::items(0, Some(s.total)));
        });
        let status = self.status.borrow().clone();
        let this = self.clone();
        tokio::spawn(async move {
            log::info!("importd: refreshing {} pictures", images.len());
            let mut set = None;
            for image in images {
                let what = source_path(&image.data).unwrap_or(&image.id).to_owned();
                this.begin(&what);
                let outcome = this.refresh_one(&image, &mut set).await;
                if set.is_some() {
                    this.update(|s| s.change_set = set);
                }
                this.count(&what, outcome);
            }
            let reader = this.reader.clone();
            let _ = tokio::task::spawn_blocking(move || reader.lock().expect("reader").stop()).await;
            let covers = this.fill_covers().await;
            this.update(|s| s.change_set = set.or(covers));
            this.update(|s| {
                s.running = false;
                s.current = None;
                log::info!(
                    "importd: refreshed: {} filled in, {} with nothing new, {} failed",
                    s.imported,
                    s.skipped,
                    s.failed
                );
            });
        });
        Ok(status)
    }

    /// Give the albums whose tracks have no `artwork` a cover: one of their own
    /// tracks' pictures, else one looked up online ([`covers`]). The changes
    /// are a change set of their own, which this returns: a document takes one
    /// change per change set, and an import has just made these tracks in its
    /// own. Undoing the import still takes its tracks away, covers and all.
    /// Nothing here fails the import: what goes wrong is logged, and an
    /// unreachable service ends the lookups.
    async fn fill_covers(&self) -> Option<i64> {
        let base = self.config.covers.clone()?;
        let tracks = match self.tracks_for_covers().await {
            Ok(t) => t,
            Err(e) => {
                log::warn!("importd: covers: finding the music: {e}");
                return None;
            }
        };
        let mut set = None;
        let set = &mut set;
        let albums = covers::albums(&tracks, now_ms() - covers::RECHECK_MS);
        let lookup = Arc::new(covers::Lookup::new(&base));
        let (mut shared, mut found, mut missed, mut looked) = (0, 0, 0, false);
        for album in &albums {
            let what = format!("cover: {}", album.title);
            let patch = match album.plan() {
                covers::Plan::Nothing => continue,
                covers::Plan::Share(hash) => {
                    shared += 1;
                    json!({"artwork": {"$blob": hash}})
                }
                covers::Plan::Look => {
                    if looked {
                        tokio::time::sleep(self.config.cover_pause).await;
                    }
                    looked = true;
                    self.begin(&what);
                    let (l, a) = (lookup.clone(), album.clone());
                    let got = tokio::task::spawn_blocking(move || l.cover(&a))
                        .await
                        .unwrap_or_else(|e| Err(covers::Miss::Unreachable(e.to_string())));
                    match got {
                        Ok(bytes) => match self.store_bytes(&bytes).await {
                            Ok(hash) => {
                                found += 1;
                                json!({"artwork": {"$blob": hash}})
                            }
                            Err(e) => {
                                log::warn!("importd: {what}: storing it: {e}");
                                continue;
                            }
                        },
                        Err(covers::Miss::Unreachable(e)) => {
                            log::warn!("importd: covers: stopped, the lookup failed: {e}");
                            break;
                        }
                        Err(miss) => {
                            if let covers::Miss::Bad(e) = &miss {
                                log::warn!("importd: {what}: {e}");
                            }
                            missed += 1;
                            json!({covers::CHECKED_FIELD: now_ms()})
                        }
                    }
                }
            };
            for id in &album.bare {
                if let Err(e) = self.patch_in(id, patch.clone(), set).await {
                    log::warn!("importd: {what}: track {id}: {e}");
                }
            }
        }
        if shared + found + missed > 0 {
            log::info!(
                "importd: covers: {found} albums found online, {shared} took a track's own, {missed} found nowhere"
            );
        }
        self.update(|s| {
            s.current = None;
            s.progress = Some(Progress::items(s.done, Some(s.total)));
        });
        *set
    }

    /// Search for `p.text`, sending the albums found with a cover as parts of
    /// request `id`, each as soon as its picture is here.
    async fn find_covers(&self, id: u64, p: FindCoversParams) -> Result<Value, BusError> {
        let text = p.text.trim().to_owned();
        if text.is_empty() || text.chars().count() > MAX_COVER_SEARCH {
            return Err(error(bus_code::BAD_REQUEST, format!("text is 1 to {MAX_COVER_SEARCH} characters")));
        }
        let track: Doc =
            serde_json::from_value(self.ask(db::SERVICE, db::method::GET, json!({"id": p.track})).await?)
                .map_err(|e| error(bus_code::BAD_REQUEST, format!("db answered oddly: {e}")))?;
        if track.doc_type != "Track" {
            return Err(error(bus_code::BAD_REQUEST, format!("{} isn't a Track", p.track)));
        }
        let Some(base) = &self.config.covers else {
            return Err(error(code::UNREACHABLE, "looking covers up is turned off"));
        };
        let lookup = Arc::new(covers::Lookup::new(base));
        // Each place is asked at once, and its pictures fetched at once.
        let mut searches = tokio::task::JoinSet::new();
        let (l, t) = (lookup.clone(), text.clone());
        searches.spawn_blocking(move || ("iTunes", l.itunes(&t)));
        if let Some(archive) = self.config.archive.clone() {
            let l = lookup.clone();
            searches.spawn_blocking(move || ("MusicBrainz", l.archive(&archive, &text)));
        }
        let mut pictures = tokio::task::JoinSet::new();
        let (mut answered, mut problem) = (false, String::new());
        let mut missing = Vec::new();
        let mut sent = BTreeSet::new();
        loop {
            tokio::select! {
                Some(found) = searches.join_next() => match found {
                    Ok((_, Ok(albums))) => {
                        answered = true;
                        for album in albums {
                            let l = lookup.clone();
                            pictures.spawn_blocking(move || (l.picture(&album.url), album));
                        }
                    }
                    Ok((place, Err(e))) => {
                        log::warn!("importd: finding covers: {place}: {e:?}");
                        missing.push(place.to_owned());
                        problem = match e {
                            covers::Miss::Unreachable(e) | covers::Miss::Bad(e) => e,
                            covers::Miss::NotFound => "the search isn't there".into(),
                        };
                    }
                    Err(e) => problem = e.to_string(),
                },
                Some(got) = pictures.join_next() => {
                    // Many albums in the archive have no picture: leave them out.
                    let Ok((Ok(bytes), album)) = got else { continue };
                    let kept = async {
                        let hash = self.store_bytes(&bytes).await?;
                        let cache = json!({"hash": hash, "doc": p.track, "expires": now_ms() + FOUND_COVER_MS});
                        let _: Value = self.db(db::method::CACHE_BLOB, cache).await?;
                        Ok::<_, String>(hash)
                    };
                    match kept.await {
                        Ok(blob) if sent.insert(blob.clone()) => {
                            let part = FoundCover { title: album.title, artist: album.artist, blob };
                            if self.bus.stream(id, to_value(part)).await.is_err() {
                                break;
                            }
                        }
                        Ok(_) => {}
                        Err(e) => log::warn!("importd: keeping a cover found: {e}"),
                    }
                }
                else => break,
            }
        }
        if answered {
            Ok(to_value(FindCoversResult { missing }))
        } else {
            Err(error(code::UNREACHABLE, problem))
        }
    }

    /// Every `Track`, with the fields [`covers::albums`] reads, as (id, data).
    async fn tracks_for_covers(&self) -> Result<Vec<(String, Value)>, String> {
        const PAGE: usize = 1000;
        let fields = ["album", "albumArtist", "artist", "artwork", covers::CHECKED_FIELD];
        let mut found = Vec::new();
        loop {
            let query = json!({"type": "Track", "fields": fields, "limit": PAGE, "offset": found.len()});
            let page: DocsResult = self.db(db::method::QUERY, query).await?;
            let n = page.docs.len();
            found.extend(page.docs.into_iter().map(|d| (d.id, Value::Object(d.data))));
            if n < PAGE {
                return Ok(found);
            }
        }
    }

    /// Change document `id` by `patch`, in change set `set` (which the first
    /// change starts, when there's none yet).
    async fn patch_in(&self, id: &str, patch: Value, set: &mut Option<i64>) -> Result<(), String> {
        let mut update = json!({"id": id, "patch": patch});
        if let Some(s) = *set {
            update["change_set"] = json!(s);
        }
        let _: Doc = self.db(db::method::UPDATE, update).await?;
        if set.is_none() {
            let versions: HistoryResult = self.db(db::method::HISTORY, json!({"id": id})).await?;
            *set = versions.versions.last().map(|v| v.change_set);
        }
        Ok(())
    }

    /// Every `Image` without a `thumb` or a `taken`, or a WebP or GIF without a
    /// `display` copy, with the fields a refresh reads.
    async fn stale_images(&self) -> Result<Vec<Doc>, String> {
        const PAGE: usize = 1000;
        let fields = ["blob", "type", "caption", SOURCE_FIELD, "width", "height", "display", "displayType"];
        let fields: Vec<&str> = fields.into_iter().chain(PHOTO_FIELDS).collect();
        let mut found = Vec::new();
        loop {
            let query = json!({
                "type": "Image",
                "where": {"$or": [
                    {"thumb": null},
                    {"taken": null},
                    {"display": null, "type": {"$in": CONVERTED_TYPES}},
                ]},
                "fields": fields,
                "limit": PAGE,
                "offset": found.len(),
            });
            let page: DocsResult = self.db(db::method::QUERY, query).await?;
            let n = page.docs.len();
            found.extend(page.docs);
            if n < PAGE {
                return Ok(found);
            }
        }
    }

    /// Read one `Image` again from its blob and fill in the photo fields it
    /// lacks (and its size), in the refresh's change set `set`.
    async fn refresh_one(&self, image: &Doc, set: &mut Option<i64>) -> Result<Outcome, String> {
        let d = &image.data;
        let hash = d.get("blob").and_then(blob_hash).ok_or("it has no blob")?;
        // Its file's name, for a date in it (and the extension, for HEIC).
        let name = match source_path(d) {
            Some(path) => path.rsplit('/').next().unwrap_or(path).to_owned(),
            None => d.get("caption").and_then(Value::as_str).unwrap_or_default().to_owned(),
        };
        let ext = match d.get("type").and_then(Value::as_str) {
            Some("image/heic") => "heic".to_owned(),
            _ => name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default(),
        };
        let reply = self
            .bus
            .request_with(
                db::SERVICE,
                db::method::GET_BLOB,
                json!({"hash": hash}),
                vec![],
                Some(BLOB_TIMEOUT),
            )
            .await
            .map_err(|e| format!("its blob: {}", message(e)))?;
        let fd = reply.fds.into_iter().next().ok_or("dbd sent its blob without a file")?;
        let blob = std::fs::File::from(fd);
        let bytes = blob.metadata().map_err(|e| format!("its blob: {e}"))?.len();
        let reader = self.reader.clone();
        let found =
            tokio::task::spawn_blocking(move || reader.lock().expect("reader").read(Ask::Image, &blob, &ext))
                .await
                .map_err(|e| e.to_string())??;
        if let Some(e) = found.problem {
            return Err(e);
        }
        let missing = |key: &str| d.get(key).is_none_or(Value::is_null);
        let mut patch = Map::new();
        // A WebP or GIF imported before it could be shown gets its display copy.
        let shown = match d.get("display").and_then(blob_hash) {
            Some(had) => Map::from_iter([("display".to_owned(), json!({"$blob": had}))]),
            None => self.display_fields(found.photo.as_ref(), &name).await,
        };
        let own = match shown.get("display") {
            Some(d) => own_thumb_display(found.photo.as_ref(), found.size).then(|| blob_hash(d)).flatten(),
            None => own_thumb(found.photo.as_ref(), found.size, bytes).then_some(hash),
        };
        for (key, value) in &shown {
            if missing(key) {
                patch.insert(key.clone(), value.clone());
            }
        }
        for (key, value) in self.photo_fields(found.photo.as_ref(), &name, None, &name, own).await {
            if missing(&key) {
                patch.insert(key, value);
            }
        }
        if let Some((w, h)) = found.size.filter(|_| missing("width") || missing("height")) {
            patch.insert("width".into(), json!(w));
            patch.insert("height".into(), json!(h));
        }
        if patch.is_empty() {
            return Ok(Outcome::Skipped);
        }
        let mut update = json!({"id": image.id, "patch": patch});
        if let Some(s) = *set {
            update["change_set"] = json!(s);
        }
        let _: Doc = self.db(db::method::UPDATE, update).await?;
        if set.is_none() {
            let versions: HistoryResult = self.db(db::method::HISTORY, json!({"id": image.id})).await?;
            *set = versions.versions.last().map(|v| v.change_set);
        }
        Ok(Outcome::Imported)
    }

    /// An `Image`'s `display` and `displayType`: the copy the reader made of a
    /// WebP or GIF to show in its place, stored as a blob. None when there's no
    /// copy, or it can't be stored (a refresh tries again). `what` names it in the log.
    async fn display_fields(&self, photo: Option<&PhotoFound>, what: &str) -> Map<String, Value> {
        let mut fields = Map::new();
        let Some(p) = photo else { return fields };
        match (&p.display, &p.no_display) {
            (Some(copy), _) => match self.store_bytes(copy).await {
                Ok(hash) => {
                    let mime = if copy.starts_with(b"\x89PNG") { "image/png" } else { "image/jpeg" };
                    fields.insert("display".into(), json!({"$blob": hash}));
                    fields.insert("displayType".into(), json!(mime));
                }
                Err(e) => log::warn!("importd: {what}: its display copy: {e}"),
            },
            (None, Some(why)) => log::info!("importd: {what}: can't be shown ({why})"),
            (None, None) => {}
        }
        fields
    }

    /// An `Image`'s fields from what the reader found in a photo: `taken` (from
    /// its EXIF, else its file `name`, else `modified`), `camera`, `location`,
    /// `orientation`, and `thumb`, the thumbnail stored as a blob (one that
    /// can't be stored leaves it without), or `own`, the picture's own blob,
    /// when it's small enough to be its thumbnail. `what` names it in the log.
    async fn photo_fields(
        &self,
        photo: Option<&PhotoFound>,
        name: &str,
        modified: Option<i64>,
        what: &str,
        own: Option<&str>,
    ) -> Map<String, Value> {
        let none = PhotoFound::default();
        let p = photo.unwrap_or(&none);
        let mut fields = Map::new();
        if let Some(t) = photo::taken(p.taken, p.offset, name, modified, self.config.zone) {
            fields.insert("taken".into(), json!(t));
        }
        if let Some(c) = &p.camera {
            fields.insert("camera".into(), json!(c));
        }
        if let Some((lat, lon)) = p.location {
            fields.insert("location".into(), json!({"lat": lat, "lon": lon}));
        }
        if let Some(o) = p.orientation {
            fields.insert("orientation".into(), json!(o));
        }
        match (own, &p.thumbnail, &p.no_thumb) {
            (Some(hash), _, _) => {
                fields.insert("thumb".into(), json!({"$blob": hash}));
            }
            (None, Some(jpeg), _) => match self.store_bytes(jpeg).await {
                Ok(hash) => {
                    fields.insert("thumb".into(), json!({"$blob": hash}));
                }
                Err(e) => log::warn!("importd: {what}: its thumbnail: {e}"),
            },
            (None, None, Some(why)) => log::info!("importd: {what}: no thumbnail ({why})"),
            (None, None, None) => {}
        }
        fields
    }

    /// Start reading `file` through, for its hash: nothing of one that isn't
    /// imported, or is too long to be.
    fn read_whole(&self, opened: &Opened, file: &File) -> Reading {
        let shown = Arc::new(AtomicBool::new(false));
        let (root, file, status, show) =
            (opened.root.clone(), file.clone(), self.status.clone(), shown.clone());
        let task = tokio::task::spawn_blocking(move || {
            if doc_type(file.kind).is_none() {
                return Ok(WholeFile::default());
            }
            if matches!(file.kind, Kind::Text | Kind::Table) && file.size > MAX_TEXT_BYTES {
                return Err(format!(
                    "too long for a document ({} KB, at most {} KB)",
                    file.size / 1024,
                    MAX_TEXT_BYTES / 1024
                ));
            }
            let f = source::open_in(&root, &file.path)?;
            // Reading it is what takes long over a share: say how far it's got,
            // once it's this file's turn.
            let mut reporter = Reporter::new(|p: Progress| {
                if show.load(Ordering::Relaxed) {
                    status.send_modify(|s| {
                        if let Some(now) = &mut s.progress {
                            now.item = Some(Box::new(p));
                        }
                    })
                }
            });
            let read = CountingReader::new(f, Some(file.size), &mut reporter);
            let hashed = hash_file(read).map_err(|e| format!("reading it: {e}"));
            reporter.finish();
            hashed
        });
        Reading { task, shown }
    }

    /// Make a document of one file, read already, unless it's there already.
    /// `set` is the import's change set, once its first document has made one.
    async fn import_one(
        &self,
        opened: &Opened,
        from: &str,
        file: &File,
        WholeFile { hash, head, modified }: WholeFile,
        set: &mut Option<i64>,
    ) -> Result<Outcome, String> {
        let Some(doc_type) = doc_type(file.kind) else { return Ok(Outcome::Ignored) };
        if file.kind == Kind::Pdf && !is_pdf(&head) {
            return Err("not a PDF (it doesn't start with %PDF-)".into());
        }
        let existing: DocsResult = self
            .db(
                db::method::QUERY,
                json!({"type": doc_type, "where": {format!("{SOURCE_FIELD}.hash"): hash}, "limit": 1}),
            )
            .await?;
        if !existing.docs.is_empty() {
            return Ok(Outcome::Skipped);
        }
        let name = file.path.rsplit('/').next().unwrap_or(&file.path);
        let origin = Origin {
            from: from.into(),
            path: file.path.clone(),
            hash: hash.clone(),
            size: Some(file.size),
            imported: now_ms(),
        };
        // A PDF's page text, written as DocumentTexts once its Document exists.
        let mut page_text = Vec::new();
        let data = match file.kind {
            Kind::Text => {
                // The whole file was read for its hash; it's small.
                let body = String::from_utf8(head).map_err(|_| "not UTF-8 text".to_owned())?;
                json!({"title": stem(name), "body": body, "format": text_format(name), SOURCE_FIELD: origin})
            }
            // Sheets makes the cells, as it knows what typed text means.
            Kind::Table => json!({"title": stem(name), "csv": any_text(&head)?, SOURCE_FIELD: origin}),
            Kind::Audio => {
                let found = self.read(opened, file, Ask::Audio).await?;
                if let Some(e) = &found.problem {
                    log::warn!("importd: {}: no tags read ({e}); importing it by its name", file.path);
                }
                let tags = found.tags;
                self.store_blob(opened, file, &hash).await?;
                // A cover that can't be stored leaves the track without one.
                let artwork = match &tags.artwork {
                    Some(art) => self
                        .store_bytes(&art.bytes)
                        .await
                        .map_err(|e| log::warn!("importd: {}: its cover: {e}", file.path))
                        .ok(),
                    None => None,
                };
                let mut track = audio::track(&tags, stem(name), &hash, artwork.as_deref());
                track.insert(SOURCE_FIELD.into(), json!(origin));
                Value::Object(track)
            }
            Kind::Pdf => {
                let found = self.read(opened, file, Ask::Pdf).await?;
                let pdf = read_pdf(found)?;
                self.store_blob(opened, file, &hash).await?;
                let data = self.pdf_data(&pdf, stem(name), &origin).await;
                page_text = pdf.text;
                data
            }
            Kind::Word => {
                let found = self.read(opened, file, Ask::Word).await?;
                if let Some(e) = found.problem {
                    return Err(e);
                }
                let mut word = found.word.ok_or("import-reader read no Word file")?;
                let mut blobs = Vec::new();
                for image in &word.images {
                    blobs.push(self.store_bytes(&image.bytes).await?);
                }
                word.title.get_or_insert_with(|| stem(name).to_owned());
                let mut data = word.data(&blobs);
                data[SOURCE_FIELD] = json!(origin);
                data
            }
            Kind::Excel => {
                let found = self.read(opened, file, Ask::Excel).await?;
                if let Some(e) = found.problem {
                    return Err(e);
                }
                let book = found.excel.ok_or("import-reader read no Excel file")?;
                json!({"title": stem(name), "excel": book, SOURCE_FIELD: origin})
            }
            Kind::Video => {
                let (found, poster) = self.probe(opened, file).await?;
                self.store_blob(opened, file, &hash).await?;
                let poster = self.keep_poster(poster, &file.path).await;
                video(&found, stem(name), video_type(name), &hash, poster.as_deref(), &origin)
            }
            _ => {
                let found = self.read(opened, file, Ask::Image).await?;
                self.store_blob(opened, file, &hash).await?;
                let mut image = json!({"blob": {"$blob": hash}, "caption": stem(name), SOURCE_FIELD: origin});
                if let Some(t) = image_type(name) {
                    image["type"] = json!(t);
                }
                if let Some((w, h)) = found.size {
                    image["width"] = json!(w);
                    image["height"] = json!(h);
                }
                let shown = self.display_fields(found.photo.as_ref(), &file.path).await;
                let own = match shown.get("display") {
                    Some(d) => {
                        own_thumb_display(found.photo.as_ref(), found.size).then(|| blob_hash(d)).flatten()
                    }
                    None => own_thumb(found.photo.as_ref(), found.size, file.size).then_some(hash.as_str()),
                };
                let fields = self.photo_fields(found.photo.as_ref(), name, modified, &file.path, own).await;
                image.as_object_mut().expect("an object").extend(shown.clone());
                image.as_object_mut().expect("an object").extend(fields);
                image
            }
        };
        let mut create = json!({"type": doc_type, "data": data});
        if let Some(s) = *set {
            create["change_set"] = json!(s);
        }
        let doc: Doc = self.db(db::method::CREATE, create).await?;
        if set.is_none() {
            let versions: HistoryResult = self.db(db::method::HISTORY, json!({"id": doc.id})).await?;
            *set = versions.versions.first().map(|v| v.change_set);
        }
        // One that can't be written fails the file; what was written stays in the
        // change set, so undoing the import still takes it all back.
        self.add_page_text(&doc.id, &page_text, *set).await?;
        Ok(Outcome::Imported)
    }

    /// The `Document` of a PDF the reader read, its bytes stored already and its
    /// thumbnail stored here (one that can't be leaves the document without).
    async fn pdf_data(&self, pdf: &reader::PdfFound, name: &str, origin: &Origin) -> Value {
        let thumbnail = match &pdf.thumbnail {
            Some(png) => self
                .store_bytes(png)
                .await
                .map_err(|e| log::warn!("importd: {}: its thumbnail: {e}", origin.path))
                .ok(),
            None => None,
        };
        document(pdf, name, &origin.hash, thumbnail.as_deref(), origin)
    }

    /// Give `Document` `doc` its pages' text, each page that has any in a
    /// `DocumentText` of its own, in change set `set`.
    async fn add_page_text(&self, doc: &str, pages: &[String], set: Option<i64>) -> Result<(), String> {
        for (i, text) in pages.iter().enumerate() {
            if text.trim().is_empty() {
                continue;
            }
            let page = json!({"document": {"$link": doc}, "page": i + 1, "text": text});
            let mut create = json!({"type": "DocumentText", "data": page});
            if let Some(s) = set {
                create["change_set"] = json!(s);
            }
            self.db::<Doc>(db::method::CREATE, create)
                .await
                .map_err(|e| format!("page {}'s text: {e}", i + 1))?;
        }
        Ok(())
    }

    /// `save_pdf`: make a document of the PDF `fd`, or find the one there is of it.
    async fn save_pdf(&self, p: SavePdfParams, fd: OwnedFd) -> Result<SavedPdf, String> {
        let program = self.config.reader.clone();
        let read = tokio::task::spawn_blocking(move || {
            let mut file = std::fs::File::from(fd);
            let size = file.metadata().map_err(|e| format!("reading it: {e}"))?.len();
            file.seek(SeekFrom::Start(0)).map_err(|e| format!("reading it: {e}"))?;
            let mut nobody = Reporter::new(|_: Progress| {});
            let whole = hash_file(CountingReader::new(
                file.try_clone().map_err(|e| e.to_string())?,
                None,
                &mut nobody,
            ))
            .map_err(|e| format!("reading it: {e}"))?;
            if !is_pdf(&whole.head) {
                return Err("it isn't a PDF".to_owned());
            }
            // A reader of its own, as an import may be using the other.
            let mut reader = Reader::new(program);
            let found = reader.read(Ask::Pdf, &file, "pdf");
            reader.stop();
            // dbd reads it from here on.
            file.seek(SeekFrom::Start(0)).map_err(|e| format!("reading it: {e}"))?;
            Ok((file, size, whole.hash, read_pdf(found?)?))
        });
        let (file, size, hash, pdf) = read.await.map_err(|e| e.to_string())??;
        let same = json!({"type": "Document", "where": {format!("{SOURCE_FIELD}.hash"): hash}, "limit": 1});
        let existing: DocsResult = self.db(db::method::QUERY, same).await?;
        if let Some(doc) = existing.docs.into_iter().next() {
            return Ok(SavedPdf { doc: doc.id });
        }
        if self.db::<BlobInfo>(db::method::BLOB_INFO, json!({"hash": hash})).await.is_err() {
            self.put_blob(file.into(), &hash).await?;
        }
        let name = file_name(&p.title.replace(['/', '\\'], "-"));
        let origin =
            Origin { from: p.from, path: format!("{name}.pdf"), hash, size: Some(size), imported: now_ms() };
        let data = self.pdf_data(&pdf, &name, &origin).await;
        let doc: Doc = self.db(db::method::CREATE, json!({"type": "Document", "data": data})).await?;
        let versions: HistoryResult = self.db(db::method::HISTORY, json!({"id": doc.id})).await?;
        let set = versions.versions.first().map(|v| v.change_set);
        if let Err(e) = self.add_page_text(&doc.id, &pdf.text, set).await {
            // Search would miss it, and saving it again would find it there: not half of it.
            let undone = self.db::<Value>(db::method::UNDO, json!({"change_set": set})).await;
            if let Err(e) = undone {
                log::warn!("importd: a PDF half saved, {}, stays: {e}", doc.id);
            }
            return Err(e);
        }
        Ok(SavedPdf { doc: doc.id })
    }

    /// `save_capture`: keep the picture in `fd` as an import of the file `p.name` would,
    /// beside any import that runs.
    async fn save_capture(&self, p: OpenFileParams, fd: OwnedFd) -> Result<SavedCapture, String> {
        let name = file_name(&p.name);
        match kinds::kind_of(&name) {
            Kind::Image => {}
            Kind::Video => return self.save_film(&name, p.from, fd).await,
            _ => return Err(format!("{name} is neither a picture nor a video")),
        }
        let n = self.mounts.fetch_add(1, Ordering::Relaxed);
        let dir = self.config.mounts.join(format!("capture-{}-{n}", std::process::id()));
        let opened = Opened::scratch(dir.clone());
        let files = tokio::task::spawn_blocking({
            let name = name.clone();
            move || {
                copy_in(fd, &dir, &name, MAX_OPEN_FILE_BYTES)?;
                source::walk_in(&dir, &[name])
            }
        });
        let files = files.await.map_err(|e| e.to_string())??;
        let file = files.first().ok_or("the picture went")?;
        let read = self.read_whole(&opened, file).task.await.map_err(|e| e.to_string())??;
        let blob = read.hash.clone();
        self.import_one(&opened, &p.from, file, read, &mut None).await?;
        let same = json!({"type": "Image", "where": {format!("{SOURCE_FIELD}.hash"): blob}, "limit": 1});
        let found: DocsResult = self.db(db::method::QUERY, same).await?;
        let doc = found.docs.into_iter().next().ok_or("its document went")?.id;
        Ok(SavedCapture { doc, blob })
    }

    /// `save_csv`: keep `p.text` as the CSV file of the `Spreadsheet` `p.doc`, in place of the
    /// one made of it before.
    async fn save_csv(&self, p: SaveCsvParams) -> Result<SavedCsv, String> {
        let title = self.sheet_title(&p.doc).await?;
        Ok(SavedCsv { doc: self.keep_sheet(&p.doc, &title, "text/csv", p.text.as_bytes()).await? })
    }

    /// `save_excel`: keep an Excel file of the `Spreadsheet` `p.doc`, in place of the one kept
    /// before.
    async fn save_excel(&self, p: SaveExcelParams) -> Result<SavedExcel, String> {
        let title = self.sheet_title(&p.doc).await?;
        let book: xlsx::Workbook = serde_json::from_value(p.book).map_err(|e| e.to_string())?;
        let bytes =
            tokio::task::spawn_blocking(move || xlsx::write(&book)).await.map_err(|e| e.to_string())?;
        let kind = protocol::import::XLSX;
        Ok(SavedExcel { doc: self.keep_sheet(&p.doc, &title, kind, &bytes).await? })
    }

    /// The title of the `Spreadsheet` `doc`, and an error if it isn't one.
    async fn sheet_title(&self, doc: &str) -> Result<String, String> {
        let sheet: Doc = self.db(db::method::GET, json!({"id": doc})).await?;
        if sheet.doc_type != "Spreadsheet" {
            return Err("it isn't a spreadsheet".to_owned());
        }
        let title = sheet.data.get("title").and_then(Value::as_str).map(str::trim).unwrap_or_default();
        Ok(if title.is_empty() { "Untitled" } else { title }.to_owned())
    }

    /// Keep `bytes` as the file of type `kind` made of the `Spreadsheet` `doc`: its id.
    async fn keep_sheet(&self, doc: &str, title: &str, kind: &str, bytes: &[u8]) -> Result<String, String> {
        let blob = self.store_bytes(bytes).await?;
        let link = json!({"$link": doc});
        let data = json!({
            "title": title, "blob": {"$blob": blob}, "type": kind, "size": bytes.len(), "spreadsheet": link,
        });
        self.keep_file("SheetFile", json!({"type": kind, "$linksTo": doc}), data).await
    }

    /// `save_word`: make a Word file of the `Writing` `p.doc`, in place of the one made of it
    /// before.
    async fn save_word(&self, p: SaveWordParams) -> Result<SavedWord, String> {
        let written: Doc = self.db(db::method::GET, json!({"id": p.doc})).await?;
        if written.doc_type != "Writing" {
            return Err("it isn't something written in Writer".to_owned());
        }
        let named = ["title", "opening"].iter().filter_map(|k| written.data.get(*k)?.as_str());
        let title = named.map(str::trim).find(|t| !t.is_empty()).unwrap_or("Untitled").to_owned();
        let (mut word, blobs) = docx::Writing::of(&Value::Object(written.data));
        let mut whole = 0;
        let mut there = Vec::new();
        for hash in &blobs {
            let image = self.word_picture(hash, docx::MAX_FILE - whole).await;
            if let Err(e) = &image {
                log::warn!("importd: a Word file goes without a picture: {e}");
            }
            whole += image.as_ref().map_or(0, |i| i.bytes.len());
            there.push(image.ok());
        }
        let missing = word.keep_images(there);
        if missing > 0 {
            word.left_out.insert("picture".to_owned(), missing);
        }
        let left_out = word.left_out.clone();
        let bytes =
            tokio::task::spawn_blocking(move || docx::write(&word)).await.map_err(|e| e.to_string())?;
        let blob = self.store_bytes(&bytes).await?;
        let link = json!({"$link": p.doc});
        let data = json!({"title": title, "blob": {"$blob": blob}, "size": bytes.len(), "writing": link});
        let same = json!({"$linksTo": p.doc});
        Ok(SavedWord { doc: self.keep_file("WordFile", same, data).await?, left_out })
    }

    /// Keep `data` as the document of type `kind` that's `same`, or as a new one: its id.
    async fn keep_file(&self, kind: &str, same: Value, data: Value) -> Result<String, String> {
        // One at a time, or two made at once would each be a file of its own.
        let _one = self.saving_file.lock().await;
        let before = json!({"type": kind, "where": same, "limit": 1});
        let before: DocsResult = self.db(db::method::QUERY, before).await?;
        let saved: Doc = match before.docs.into_iter().next() {
            Some(d) => self.db(db::method::UPDATE, json!({"id": d.id, "patch": data})).await?,
            None => self.db(db::method::CREATE, json!({"type": kind, "data": data})).await?,
        };
        Ok(saved.id)
    }

    /// The picture that's blob `hash`, if a Word file may have it and it's at most `room` bytes.
    async fn word_picture(&self, hash: &str, room: usize) -> Result<docx::Image, String> {
        let get = json!({"hash": hash});
        let reply = self
            .bus
            .request_with(db::SERVICE, db::method::GET_BLOB, get, vec![], Some(BLOB_TIMEOUT))
            .await
            .map_err(|e| message(e).to_string())?;
        let fd = reply.fds.into_iter().next().ok_or("dbd sent its blob without a file")?;
        let bytes = tokio::task::spawn_blocking(move || {
            let mut bytes = Vec::new();
            std::fs::File::from(fd).take(room as u64 + 1).read_to_end(&mut bytes).map(|_| bytes)
        });
        let bytes = bytes.await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        if bytes.len() > room {
            return Err("the file would be too big".to_owned());
        }
        docx::Image::of(bytes).ok_or_else(|| "it's neither a PNG nor a JPEG".to_owned())
    }

    /// Store `bytes` (a cover picture) as a blob, unless dbd has it already: its hash.
    async fn store_bytes(&self, bytes: &[u8]) -> Result<String, String> {
        let mut h = ::db::sha256::Sha256::default();
        h.update(bytes);
        let hash = h.hex();
        if self.db::<BlobInfo>(db::method::BLOB_INFO, json!({"hash": hash})).await.is_ok() {
            return Ok(hash);
        }
        // put_blob takes a descriptor: write the bytes to a file nobody else sees,
        // open it, and unlink it before sending.
        let n = self.mounts.fetch_add(1, Ordering::Relaxed);
        std::fs::create_dir_all(&self.config.mounts).map_err(|e| e.to_string())?;
        let path = self.config.mounts.join(format!(".bytes-{}-{n}", std::process::id()));
        std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
        let file = std::fs::File::open(&path);
        let _ = std::fs::remove_file(&path);
        self.put_blob(file.map_err(|e| e.to_string())?.into(), &hash).await?;
        Ok(hash)
    }

    /// Have `import-reader` read `ask` from `file`. An error means the reader
    /// itself failed on it (crashed, hung, answered nonsense): the file fails.
    async fn read(&self, opened: &Opened, file: &File, ask: Ask) -> Result<reader::Found, String> {
        let (root, path, reader) = (opened.root.clone(), file.path.clone(), self.reader.clone());
        tokio::task::spawn_blocking(move || {
            let f = source::open_in(&root, &path)?;
            let ext = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
            reader.lock().expect("reader").read(ask, &f, &ext)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// `save_capture` of a recording. It's read where it is: it can be larger than all of
    /// memory, where [`Self::save_capture`] puts a picture.
    async fn save_film(&self, name: &str, from: String, fd: OwnedFd) -> Result<SavedCapture, String> {
        use std::io::{Seek, SeekFrom};
        let film = std::fs::File::from(fd);
        // They all read the same open file, one after the other, each from its start.
        let again = |f: &std::fs::File| -> Result<std::fs::File, String> {
            let mut f = f.try_clone().map_err(|e| e.to_string())?;
            f.seek(SeekFrom::Start(0)).map_err(|e| format!("reading it: {e}"))?;
            Ok(f)
        };
        let size = film.metadata().map_err(|e| e.to_string())?.len();
        let (found, poster) = self.probe_file(again(&film)?.into()).await?;
        let hash = self.put_any_blob(again(&film)?.into()).await?;
        let poster = self.keep_poster(poster, name).await;
        let origin =
            Origin { from, path: name.into(), hash: hash.clone(), size: Some(size), imported: now_ms() };
        let data = video(&found, stem(name), video_type(name), &hash, poster.as_deref(), &origin);
        let doc: Doc = self.db(db::method::CREATE, json!({"type": "Video", "data": data})).await?;
        Ok(SavedCapture { doc: doc.id, blob: hash })
    }

    /// Store a video's poster; one that can't be leaves the video without.
    async fn keep_poster(&self, poster: Option<OwnedFd>, path: &str) -> Option<String> {
        let kept = self.put_any_blob(poster?).await;
        kept.map_err(|e| log::warn!("importd: {path}: its poster: {e}")).ok()
    }

    /// Have videod say what video `file` is, and decode its poster frame. videod
    /// reads containers anyway (as it plays them); importd never does.
    async fn probe(&self, opened: &Opened, file: &File) -> Result<(ProbeResult, Option<OwnedFd>), String> {
        self.probe_file(opened.open(&file.path).map_err(|e| format!("opening it: {e}"))?.into()).await
    }

    async fn probe_file(&self, fd: OwnedFd) -> Result<(ProbeResult, Option<OwnedFd>), String> {
        let reply = self
            .bus
            .request_with(video::SERVICE, video::method::PROBE, Value::Null, vec![fd], Some(PROBE_TIMEOUT))
            .await
            .map_err(|e| format!("not a video that can be played: {}", message(e)))?;
        let found: ProbeResult = serde_json::from_value(reply.result).map_err(|e| e.to_string())?;
        let poster = if found.poster { reply.fds.into_iter().next() } else { None };
        Ok((found, poster))
    }

    /// Send `fd` to dbd as a blob, whatever it holds (a poster videod made): its hash.
    async fn put_any_blob(&self, fd: OwnedFd) -> Result<String, String> {
        let reply = self
            .bus
            .request_with(db::SERVICE, db::method::PUT_BLOB, Value::Null, vec![fd], Some(BLOB_TIMEOUT))
            .await
            .map_err(|e| format!("storing it: {}", message(e)))?;
        let info: BlobInfo = serde_json::from_value(reply.result).map_err(|e| e.to_string())?;
        Ok(info.hash)
    }

    /// Store `file` as a blob, unless dbd has it already.
    async fn store_blob(&self, opened: &Opened, file: &File, hash: &str) -> Result<(), String> {
        if self.db::<BlobInfo>(db::method::BLOB_INFO, json!({"hash": hash})).await.is_ok() {
            return Ok(());
        }
        let fd: OwnedFd = opened.open(&file.path).map_err(|e| format!("opening it: {e}"))?.into();
        self.put_blob(fd, hash).await
    }

    /// Send `fd` to dbd as a blob, which should have hash `hash`.
    async fn put_blob(&self, fd: OwnedFd, hash: &str) -> Result<(), String> {
        let reply = self
            .bus
            .request_with(db::SERVICE, db::method::PUT_BLOB, Value::Null, vec![fd], Some(BLOB_TIMEOUT))
            .await
            .map_err(|e| format!("storing it: {}", message(e)))?;
        let info: BlobInfo = serde_json::from_value(reply.result).map_err(|e| e.to_string())?;
        if info.hash != hash {
            return Err("it changed while it was read".into());
        }
        Ok(())
    }

    async fn db<T: DeserializeOwned>(&self, method: &str, params: Value) -> Result<T, String> {
        let v =
            self.bus.request(db::SERVICE, method, params).await.map_err(|e| format!("db: {}", message(e)))?;
        serde_json::from_value(v).map_err(|e| format!("db answered oddly: {e}"))
    }

    async fn ask(&self, to: &str, method: &str, params: Value) -> Result<Value, BusError> {
        self.bus.request(to, method, params).await.map_err(|e| match e {
            CallError::Bus(e) => e,
            CallError::Disconnected => error(code::UNREACHABLE, "the bus closed the connection"),
        })
    }
}

/// A name for a file another service sent, safe to make in a folder: no
/// folders, no leading dots (hidden files are passed over), no control
/// characters, at most 200 bytes.
fn file_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let clean: String = base.chars().map(|c| if c.is_control() { '_' } else { c }).collect();
    let clean = clean.trim().trim_start_matches('.');
    let mut out = String::new();
    for c in clean.chars() {
        if out.len() + c.len_utf8() > 200 {
            break;
        }
        out.push(c);
    }
    if out.is_empty() { "file".into() } else { out }
}

/// Copy file `fd` into new folder `dir` as `name`, at most `max` bytes.
fn copy_in(fd: OwnedFd, dir: &std::path::Path, name: &str, max: u64) -> Result<(), String> {
    let mut from = std::fs::File::from(fd);
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut to = std::fs::File::create(dir.join(name)).map_err(|e| format!("{name}: {e}"))?;
    let copied =
        std::io::copy(&mut (&mut from).take(max + 1), &mut to).map_err(|e| format!("reading it: {e}"))?;
    if copied > max {
        return Err(format!("it's larger than {} MB", max / (1024 * 1024)));
    }
    Ok(())
}

fn message(e: CallError) -> String {
    match e {
        CallError::Bus(e) => e.message,
        CallError::Disconnected => "the bus closed the connection".into(),
    }
}

/// A video's `Video`: what videod found, each value checked (videod read the
/// file, which is untrusted), with its blob, its poster's and where it came from.
fn video(
    found: &ProbeResult,
    title: &str,
    mime: &str,
    hash: &str,
    poster: Option<&str>,
    origin: &Origin,
) -> Value {
    let mut d = json!({"title": title, "video": {"$blob": hash}, "type": mime, SOURCE_FIELD: origin});
    if (1.0..=120.0).contains(&found.frame_rate) {
        d["frameRate"] = json!(found.frame_rate);
    }
    let side = |n: Option<u32>| n.filter(|n| (1..=16_384).contains(n));
    if let (Some(w), Some(h)) = (side(found.width), side(found.height)) {
        d["width"] = json!(w);
        d["height"] = json!(h);
    }
    if let Some(secs) = found.duration.filter(|d| d.is_finite() && *d >= 0.0) {
        d["duration"] = json!(secs);
    }
    if let Some(p) = poster {
        d["poster"] = json!({"$blob": p});
    }
    d
}

/// What the reader read of a PDF. One it can't open is an error; a locked one isn't.
fn read_pdf(found: reader::Found) -> Result<reader::PdfFound, String> {
    match found.problem {
        Some(e) => Err(e),
        None => found.pdf.ok_or_else(|| "import-reader read no PDF".into()),
    }
}

/// A PDF's `Document`: what the reader found (checked), with its blob, its
/// thumbnail's blob and where it came from. Its title is the file's own, else
/// the file's name (`stem`).
fn document(
    pdf: &reader::PdfFound,
    stem: &str,
    hash: &str,
    thumbnail: Option<&str>,
    origin: &Origin,
) -> Value {
    let mut d = json!({
        "blob": {"$blob": hash},
        "type": "application/pdf",
        "title": pdf.title.as_deref().unwrap_or(stem),
        SOURCE_FIELD: origin,
    });
    if pdf.locked {
        d["locked"] = json!(true);
        return d;
    }
    for (key, value) in [("author", &pdf.author), ("subject", &pdf.subject), ("keywords", &pdf.keywords)] {
        if let Some(v) = value {
            d[key] = json!(v);
        }
    }
    for (key, value) in [("created", pdf.created), ("modified", pdf.modified)] {
        if let Some(v) = value {
            d[key] = json!(v);
        }
    }
    if let Some(n) = pdf.pages {
        d["pages"] = json!(n);
    }
    if let Some((w, h)) = pdf.page_size {
        d["pageSize"] = json!({"width": w, "height": h});
    }
    if let Some(t) = thumbnail {
        d["thumbnail"] = json!({"$blob": t});
    }
    if !pdf.outline.is_empty() {
        let outline: Vec<Value> = pdf
            .outline
            .iter()
            .map(|o| {
                let mut e = json!({"title": o.title, "depth": o.depth});
                if let Some(p) = o.page {
                    e["page"] = json!(p);
                }
                e
            })
            .collect();
        d["outline"] = json!(outline);
    }
    d["textPages"] = json!(pdf.text.len());
    d
}

/// Whether a picture of `bytes` bytes and the `size` the reader found is its own
/// thumbnail: the reader says so, and its size and bytes say it may be, since a
/// reader in a bad file's hands could claim it of a 50 MB photo.
fn own_thumb(photo: Option<&PhotoFound>, size: Option<(u32, u32)>, bytes: u64) -> bool {
    photo.is_some_and(|p| p.own_thumb)
        && bytes <= reader::MAX_OWN_THUMB_BYTES
        && size.is_some_and(|(w, h)| thumb::small_enough(w, h))
}

/// Whether a picture converted for showing has a display copy that may be its
/// own thumbnail: the reader says so, and the picture's size says it may be (the
/// copy's bytes were bounded by the reader, and are checked by importd's store).
fn own_thumb_display(photo: Option<&PhotoFound>, size: Option<(u32, u32)>) -> bool {
    photo.is_some_and(|p| {
        p.own_thumb && p.display.as_ref().is_some_and(|d| d.len() as u64 <= reader::MAX_OWN_THUMB_BYTES)
    }) && size.is_some_and(|(w, h)| thumb::small_enough(w, h))
}

/// The path of the file a document was imported from, if it was imported (an
/// `Image` saved from the clipboard or the Editor wasn't, and has no source).
fn source_path(d: &Map<String, Value>) -> Option<&str> {
    d.get(SOURCE_FIELD)?.get("path")?.as_str()
}

/// The hash in a `{"$blob": hash}`.
fn blob_hash(v: &Value) -> Option<&str> {
    v.get("$blob").and_then(Value::as_str)
}

/// The types of picture `import-reader` converts for showing.
const CONVERTED_TYPES: [&str; 3] = ["image/webp", "image/gif", "image/heic"];

/// The fields of an `Image` a photo's EXIF and thumbnail fill in.
const PHOTO_FIELDS: [&str; 5] = ["taken", "thumb", "camera", "location", "orientation"];

/// The type of the document a file of `kind` is made into, if it's imported at all.
fn doc_type(kind: Kind) -> Option<&'static str> {
    match kind {
        Kind::Text => Some("TextDocument"),
        Kind::Table => Some("Spreadsheet"),
        Kind::Image => Some("Image"),
        Kind::Audio => Some("Track"),
        Kind::Pdf => Some("Document"),
        Kind::Word => Some("Writing"),
        Kind::Excel => Some("Spreadsheet"),
        Kind::Video => Some("Video"),
        Kind::Folder | Kind::Other => None,
    }
}

/// What reading a file through says about it.
#[derive(Debug, Default)]
struct WholeFile {
    /// Its SHA-256, in hex.
    hash: String,
    /// Its first [`MAX_TEXT_BYTES`]: all of a text file.
    head: Vec<u8>,
    /// When it was last changed, in ms since the epoch.
    modified: Option<i64>,
}

/// A file being read through (see [`Service::read_whole`]).
struct Reading {
    task: tokio::task::JoinHandle<Result<WholeFile, String>>,
    /// Set once it's the file the status is about, so its progress shows.
    shown: Arc<AtomicBool>,
}

/// The most bytes two files may have for the second to be read while the first is
/// stored. Storing reads a file again, from the kernel's cache of it; reading a
/// big one meanwhile could push it out, and it would come over the network twice.
const READ_AHEAD_BYTES: u64 = 64 << 20;

/// Whether to read `next` while `file` is stored.
fn reads_ahead(file: &File, next: &File) -> bool {
    file.size.saturating_add(next.size) <= READ_AHEAD_BYTES
}

/// What importing one file (or refreshing one picture) did.
enum Outcome {
    Imported,
    Skipped,
    Ignored,
}

/// A TCP connection to `host`'s `port`, with timeouts on everything done on it
/// (they stay with the socket when it's passed to import-reader).
fn connect(host: &str, port: u16) -> Result<std::net::TcpStream, String> {
    use std::net::ToSocketAddrs;
    let addr = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("cannot find {host}: {e}"))?
        .next()
        .ok_or_else(|| format!("cannot find {host}"))?;
    let stream = std::net::TcpStream::connect_timeout(&addr, SHARES_CONNECT)
        .map_err(|e| format!("cannot reach {host}: {e}"))?;
    stream.set_read_timeout(Some(SHARES_IO)).map_err(|e| e.to_string())?;
    stream.set_write_timeout(Some(SHARES_IO)).map_err(|e| e.to_string())?;
    Ok(stream)
}

/// A file's SHA-256 in hex, its first bytes (all of a text file small enough to
/// be a document), and when it was last changed, in milliseconds since the
/// Unix epoch.
fn hash_file<F: FnMut(Progress)>(mut f: CountingReader<'_, std::fs::File, F>) -> std::io::Result<WholeFile> {
    let modified = f
        .get_ref()
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64);
    let mut hash = ::db::sha256::Sha256::default();
    let mut head = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        let room = (MAX_TEXT_BYTES as usize).saturating_sub(head.len());
        head.extend_from_slice(&buf[..n.min(room)]);
    }
    Ok(WholeFile { hash: hash.hex(), head, modified })
}

/// The drives to tell apps about: each serial number once (two drives can share
/// one, if one was copied from the other; the first is the one opened).
fn listed(volumes: Vec<drives::Volume>) -> Vec<UsbDrive> {
    let mut seen = std::collections::HashSet::new();
    volumes
        .into_iter()
        .filter(|v| seen.insert(v.serial.clone()))
        .map(|v| UsbDrive { serial: v.serial, label: v.label, bytes: v.bytes })
        .collect()
}

/// The least time between two parts of a `watch`.
const WATCH_EVERY: Duration = Duration::from_millis(100);

/// Follow the import's status for `watch` request `id`: now, then as it
/// changes, at most every [`WATCH_EVERY`], until the requester goes.
async fn watch(bus: Client, service: Arc<Service>, id: u64) {
    let mut changes = service.status.subscribe();
    loop {
        let now = to_value(changes.borrow_and_update().clone());
        if bus.stream(id, now).await.is_err() {
            break;
        }
        tokio::time::sleep(WATCH_EVERY).await;
        if changes.changed().await.is_err() {
            break;
        }
    }
    service.watchers.lock().expect("watchers").remove(&id);
}

/// Serve `config` on `bus`, which must already have claimed `import`.
pub async fn serve(bus: Client, config: Config) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    source::release_stale(&config.mounts);
    config.drives.release_stale();
    let reader = Arc::new(Mutex::new(Reader::new(config.reader.clone())));
    let service = Arc::new(Service {
        bus: bus.clone(),
        config,
        status: tokio::sync::watch::Sender::new(ImportStatus::default()),
        watchers: Mutex::default(),
        mounts: AtomicU64::new(0),
        saving_file: tokio::sync::Mutex::new(()),
        reader,
    });
    // The Activity Monitor hears of each import and refresh.
    let activity = bus_client::activity::follow(
        bus.clone(),
        protocol::import::SERVICE,
        "import",
        service.status.subscribe(),
        |s: &ImportStatus| {
            s.running.then(|| {
                let title = match &s.source {
                    Some(source) => format!("Importing from {source}"),
                    None => "Refreshing picture details".to_owned(),
                };
                bus_client::activity::Work::new(title, s.progress.clone())
            })
        },
    );
    while let Some(incoming) = requests.next().await {
        match incoming {
            Incoming::Request { id, method, from, .. } if !may_call(from.as_ref(), &method) => {
                let refused = match method.as_str() {
                    method::SAVE_CSV => "only Sheets may save CSV files",
                    method::SAVE_EXCEL => "only Sheets may save Excel files",
                    method::SAVE_WORD => "only Writer may save Word files",
                    _ => "this app may not ask that of import",
                };
                let _ = bus.respond(id, Err(error(bus_code::PERMISSION_DENIED, refused))).await;
            }
            Incoming::Request { id, method, stream, .. } if method == method::WATCH => {
                if !stream {
                    let e = error(bus_code::BAD_REQUEST, "watch must be sent as a streamed request");
                    let _ = bus.respond(id, Err(e)).await;
                    continue;
                }
                let task = tokio::spawn(watch(bus.clone(), service.clone(), id));
                service.watchers.lock().expect("watchers").insert(id, task.abort_handle());
            }
            Incoming::Request { id, method, params, stream, .. } if method == method::FIND_COVERS => {
                if !stream {
                    let e = error(bus_code::BAD_REQUEST, "find_covers must be sent as a streamed request");
                    let _ = bus.respond(id, Err(e)).await;
                    continue;
                }
                let (bus, service) = (bus.clone(), service.clone());
                // Held until the task is listed, so it can't end before it is.
                let mut watchers = service.watchers.lock().expect("watchers");
                let this = service.clone();
                let task = tokio::spawn(async move {
                    let answer = match parse(params) {
                        Ok(p) => this.find_covers(id, p).await,
                        Err(e) => Err(e),
                    };
                    let _ = bus.respond(id, answer).await;
                    this.watchers.lock().expect("watchers").remove(&id);
                });
                watchers.insert(id, task.abort_handle());
            }
            Incoming::Request { id, method, params, fds, .. } if method == method::OPEN_FILE => {
                let (bus, service) = (bus.clone(), service.clone());
                tokio::spawn(async move {
                    let answer = match (parse(params), fds.into_iter().next()) {
                        (Ok(p), Some(fd)) => {
                            let doc = service.import_sent(p, fd, MAX_OPEN_FILE_BYTES).await;
                            service.open_doc(doc).await.map(to_value)
                        }
                        (Err(e), _) => Err(e),
                        (_, None) => {
                            Err(error(bus_code::BAD_REQUEST, "open_file takes the file as a descriptor"))
                        }
                    };
                    let _ = bus.respond(id, answer).await;
                });
            }
            Incoming::Request { id, method, params, fds, from, .. } if method == method::IMPORT_FILE => {
                let (bus, service) = (bus.clone(), service.clone());
                tokio::spawn(async move {
                    let answer = match (parse(params), fds.into_iter().next()) {
                        _ if !may_import_files(from.as_ref()) => {
                            Err(error(bus_code::PERMISSION_DENIED, "only backup may import files it's sent"))
                        }
                        (Ok(p), Some(fd)) => service
                            .import_sent(p, fd, MAX_IMPORT_FILE_BYTES)
                            .await
                            .map(|doc| to_value(OpenResult { doc })),
                        (Err(e), _) => Err(e),
                        (_, None) => {
                            Err(error(bus_code::BAD_REQUEST, "import_file takes the file as a descriptor"))
                        }
                    };
                    let _ = bus.respond(id, answer).await;
                });
            }
            Incoming::Request { id, method, params, fds, from, .. } if method == method::SAVE_PDF => {
                let (bus, service) = (bus.clone(), service.clone());
                tokio::spawn(async move {
                    let answer = match (parse(params), fds.into_iter().next()) {
                        _ if !may_save_pdfs(from.as_ref()) => {
                            Err(error(bus_code::PERMISSION_DENIED, "only print may save PDFs"))
                        }
                        (Ok(p), Some(fd)) => service
                            .save_pdf(p, fd)
                            .await
                            .map(to_value)
                            .map_err(|e| error(code::UNREACHABLE, e)),
                        (Err(e), _) => Err(e),
                        (_, None) => {
                            Err(error(bus_code::BAD_REQUEST, "save_pdf takes the PDF as a descriptor"))
                        }
                    };
                    let _ = bus.respond(id, answer).await;
                });
            }
            Incoming::Request { id, method, params, fds, from, .. } if method == method::SAVE_CAPTURE => {
                let (bus, service) = (bus.clone(), service.clone());
                tokio::spawn(async move {
                    let answer = match (parse(params), fds.into_iter().next()) {
                        _ if !may_save_captures(from.as_ref()) => {
                            Err(error(bus_code::PERMISSION_DENIED, "only the compositor may save captures"))
                        }
                        (Ok(p), Some(fd)) => service
                            .save_capture(p, fd)
                            .await
                            .map(to_value)
                            .map_err(|e| error(code::UNREACHABLE, e)),
                        (Err(e), _) => Err(e),
                        (_, None) => Err(error(
                            bus_code::BAD_REQUEST,
                            "save_capture takes the picture as a descriptor",
                        )),
                    };
                    let _ = bus.respond(id, answer).await;
                });
            }
            Incoming::Request { id, method, from, .. }
                if [method::READ_TEXT, method::SAVE_TEXT, method::DELETE_TEXT].contains(&method.as_str())
                    && !may_use_text_files(from.as_ref()) =>
            {
                let refused = error(
                    bus_code::PERMISSION_DENIED,
                    "only the Passwords app may read and write text files",
                );
                let _ = bus.respond(id, Err(refused)).await;
            }
            Incoming::Request { id, method, params, .. } => {
                let (bus, service) = (bus.clone(), service.clone());
                tokio::spawn(async move {
                    let answer = service.call(&method, params).await;
                    let _ = bus.respond(id, answer).await;
                });
            }
            Incoming::Cancel { id } => {
                if let Some(task) = service.watchers.lock().expect("watchers").remove(&id) {
                    task.abort();
                }
            }
        }
    }
    activity.abort();
    Ok(())
}

#[cfg(test)]
mod source_tests {
    use super::*;

    #[test]
    fn a_picture_with_no_source_has_no_source_path() {
        // A refresh once panicked on an Image saved from the clipboard, which
        // has no source, and its status said "running" for ever after.
        let map = |v: Value| v.as_object().cloned().unwrap();
        assert_eq!(source_path(&map(json!({"blob": {"$blob": "ab"}, "type": "image/heic"}))), None);
        assert_eq!(source_path(&map(json!({SOURCE_FIELD: {"kind": "folder"}}))), None);
        assert_eq!(
            source_path(&map(json!({SOURCE_FIELD: {"path": "DCIM/IMG_1.HEIC"}}))),
            Some("DCIM/IMG_1.HEIC")
        );
    }
}

#[cfg(test)]
mod saver_tests {
    use super::*;

    #[test]
    fn a_limited_app_may_call_its_own_methods_and_nothing_else() {
        let app = |id: &str| Some(Sender::App { app: id.to_owned(), conn: 1 });
        let files = app("org.moxon-os.files");
        let others = [
            method::IMPORT,
            method::IMPORT_FILE,
            method::OPEN,
            method::OPEN_FILE,
            method::LOGIN,
            method::LOGOUT,
            method::STATUS,
            method::WATCH,
            method::REFRESH,
            method::READ_TEXT,
            method::SAVE_TEXT,
            method::DELETE_TEXT,
            method::UNDO,
        ];
        for (id, own) in LIMITED {
            let limited = app(id);
            for m in others {
                assert!(!may_call(limited.as_ref(), m), "{id} {m}");
                assert!(may_call(files.as_ref(), m), "{m}");
            }
            for m in LIMITED.iter().flat_map(|l| l.1) {
                assert_eq!(may_call(limited.as_ref(), m), own.contains(m), "{id} {m}");
            }
        }
        for m in SAVING {
            assert!(!may_call(files.as_ref(), m) && !may_call(None, m), "{m}");
        }
        assert!(may_call(files.as_ref(), method::BROWSE) && may_call(files.as_ref(), method::COPY_FILE));
    }
}

#[cfg(test)]
mod read_ahead_tests {
    use super::*;

    #[test]
    fn only_files_that_fit_in_the_cache_together_are_read_ahead() {
        let of = |size| File { path: "a.mp3".into(), size, kind: Kind::Audio };
        assert!(reads_ahead(&of(5_000_000), &of(9_000_000)));
        assert!(!reads_ahead(&of(5_000_000), &of(READ_AHEAD_BYTES)), "a big one next");
        assert!(!reads_ahead(&of(READ_AHEAD_BYTES), &of(5_000_000)), "a big one now");
        assert!(!reads_ahead(&of(u64::MAX), &of(1)));
    }
}

#[cfg(test)]
mod login_tests {
    use super::*;

    #[test]
    fn a_kept_password_names_its_login() {
        let login = |host: &str, user: &str| Some(Login { host: host.into(), user: user.into() });
        assert_eq!(login_of(&secret_name("192.168.1.20", "josh")), login("192.168.1.20", "josh"));
        assert_eq!(login_of("smb:me@work.com@nas.local"), login("nas.local", "me@work.com"));
        assert_eq!(login_of("oauth:google"), None);
        assert_eq!(login_of("smb:@host"), None);
    }
}
