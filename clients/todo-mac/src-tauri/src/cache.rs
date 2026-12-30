//! The library's files that have been downloaded: a folder of blobs named by their
//! hashes ([`db::Blobs`]), up to a size. The least recently used go first; a blob's
//! modification time is when it was last used.
//!
//! A file is downloaded when it's asked for. A small one comes in a pack with others,
//! which are kept too, so a screenful of thumbnails asked for at once is one download:
//! whoever asks for a file in a pack that's on its way waits for that. Its files are
//! written without waiting for the disk, and checked against their hashes when used.
//!
//! A file opened in another app needs a name, so it's copied (APFS shares the bytes) to
//! `opened/HASH/NAME`, read-only, and goes when the blob does.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

use backup_crypto::VaultKey;
use backupd::offsite::client::Client;
use backupd::offsite::state::State;
use backupd::offsite::{self, files};
use db::Blobs;

/// How much the app keeps: less on a phone, which has less room.
pub const CACHE_BYTES: u64 = if cfg!(target_os = "ios") { 1 << 30 } else { 2 << 30 };
/// Files this big or smaller are quick to check, and may be damaged by a power cut.
/// Those in packs are.
const SMALL: u64 = offsite::format::ALONE;
/// Downloads at once for what's on screen. A pack may take 16 MB of memory.
const AT_ONCE: usize = 3;
/// After the server couldn't be reached, how long pictures on screen don't try it again.
const OFFLINE: Duration = Duration::from_secs(10);

/// What to call what the app is on.
const THIS: &str = if cfg!(target_os = "ios") { "iPhone" } else { "Mac" };

/// Why a file is wanted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    /// It's on screen, one of many.
    Shown,
    /// It was picked: it doesn't wait for those.
    Picked,
}

/// Why there's no file, in words for the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoFile {
    NotJoined,
    Offline,
    /// No device has told where it is.
    NotSent,
    Other(String),
}

impl std::fmt::Display for NoFile {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            NoFile::NotJoined => "Join your vault first: its files are on the backup server.",
            NoFile::Offline => "Can't reach the backup server. Check your connection, then try again.",
            NoFile::NotSent => {
                "This file isn't on the backup server yet. The device that has it will send it."
            }
            NoFile::Other(why) => why,
        })
    }
}

impl From<offsite::Error> for NoFile {
    fn from(e: offsite::Error) -> NoFile {
        match e {
            offsite::Error::Network(_) => NoFile::Offline,
            offsite::Error::Refused(why) => {
                NoFile::Other(format!("The backup server doesn't accept this {THIS} any more: {why}"))
            }
            offsite::Error::Damaged { .. } => {
                NoFile::Other("The backup server's copy of this file is damaged.".into())
            }
            e => NoFile::Other(format!("Couldn't get the file: {e}")),
        }
    }
}

pub struct FileCache {
    blobs: Blobs,
    opened: PathBuf,
    limit: u64,
    /// Files being used just now, by how many: never deleted.
    using: Mutex<HashMap<String, usize>>,
    /// Downloads on their way, by the pack or file: held while it's downloading.
    coming: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// How many downloads for the screen may still start.
    free: (Mutex<usize>, Condvar),
    unreachable: Mutex<Option<Instant>>,
    /// Held while a copy is made in `opened`.
    naming: Mutex<()>,
}

/// Counts a file as being used, until dropped.
struct Using<'a>(&'a FileCache, &'a str);

impl Drop for Using<'_> {
    fn drop(&mut self) {
        let mut using = self.0.using.lock().expect("using lock");
        if let Some(n) = using.get_mut(self.1) {
            *n -= 1;
            if *n == 0 {
                using.remove(self.1);
            }
        }
    }
}

/// One of the downloads for the screen, until dropped.
struct Turn<'a>(&'a FileCache);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        *self.0.free.0.lock().expect("free lock") += 1;
        self.0.free.1.notify_one();
    }
}

fn is_whole(hash: &str, path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|bytes| protocol::sha256::hex(&bytes) == hash)
}

fn io(path: &Path, e: std::io::Error) -> NoFile {
    NoFile::Other(format!("{}: {e}", path.display()))
}

fn db(e: db::Error) -> NoFile {
    NoFile::Other(e.to_string())
}

impl FileCache {
    /// The cache in `dir`, keeping about `limit` bytes.
    pub fn open(dir: &Path, limit: u64) -> Result<FileCache, String> {
        Ok(FileCache {
            blobs: Blobs::cache(dir.join("blobs"), SMALL).map_err(|e| e.to_string())?,
            opened: dir.join("opened"),
            limit,
            using: Mutex::default(),
            coming: Mutex::default(),
            free: (Mutex::new(AT_ONCE), Condvar::new()),
            unreachable: Mutex::default(),
            naming: Mutex::default(),
        })
    }

    /// Call `f` with the path of blob `hash`, downloaded first if it isn't here. The
    /// file stays at least until `f` returns. `record` is the [`State`] file that says
    /// where files are; `progress` gets the bytes there so far, and in all.
    pub fn with<T>(
        &self,
        (vault, client, record): (&VaultKey, &Client, &Path),
        hash: &str,
        want: Want,
        progress: &mut dyn FnMut(u64, u64),
        f: impl FnOnce(&Path) -> Result<T, NoFile>,
    ) -> Result<T, NoFile> {
        let path = self.blobs.path(hash).map_err(db)?;
        *self.using.lock().expect("using lock").entry(hash.to_owned()).or_default() += 1;
        let _using = Using(self, hash);
        if !self.used(hash, &path) {
            let state = State::open(record)?;
            let file = state.file(hash)?.ok_or(NoFile::NotSent)?;
            let what = file.parts.first().filter(|p| p.at.packed).map_or(hash, |p| &p.at.object).to_owned();
            let coming = self.coming.lock().expect("coming lock").entry(what.clone()).or_default().clone();
            let waited;
            let got = {
                let _mine = coming.lock().unwrap_or_else(|e| e.into_inner());
                // It may have come while waiting.
                waited = self.used(hash, &path);
                if waited {
                    Ok(true)
                } else {
                    self.download(want, || {
                        files::fetch_telling(vault, client, &state, &self.blobs, hash, progress)
                    })
                }
            };
            let mut all = self.coming.lock().expect("coming lock");
            // This one's, and the map's.
            if Arc::strong_count(&coming) <= 2 {
                all.remove(&what);
            }
            drop(all);
            if !got? {
                return Err(NoFile::NotSent);
            }
            if !waited {
                self.make_room()?;
            }
        }
        f(&path)
    }

    /// Whether blob `hash` is here, at `path`, marked as used now if so.
    fn used(&self, hash: &str, path: &Path) -> bool {
        match std::fs::File::open(path) {
            Ok(file) => {
                if file.metadata().is_ok_and(|m| m.len() <= SMALL) && !is_whole(hash, path) {
                    log::warn!("{} is damaged: getting it again", path.display());
                    let _ = self.blobs.remove(hash);
                    return false;
                }
                if let Err(e) = file.set_modified(SystemTime::now()) {
                    log::warn!("{}: {e}", path.display());
                }
                true
            }
            Err(_) => false,
        }
    }

    fn download(&self, want: Want, fetch: impl FnOnce() -> offsite::Result<bool>) -> Result<bool, NoFile> {
        let _turn = (want == Want::Shown).then(|| {
            let free = self.free.0.lock().expect("free lock");
            *self.free.1.wait_while(free, |n| *n == 0).expect("free lock") -= 1;
            Turn(self)
        });
        let since = *self.unreachable.lock().expect("unreachable lock");
        if want == Want::Shown && since.is_some_and(|t| t.elapsed() < OFFLINE) {
            return Err(NoFile::Offline);
        }
        let got = fetch().map_err(NoFile::from);
        *self.unreachable.lock().expect("unreachable lock") =
            (got == Err(NoFile::Offline)).then(Instant::now);
        got
    }

    /// Delete the files used longest ago until the rest are within the limit. Those being
    /// used stay, however big.
    fn make_room(&self) -> Result<(), NoFile> {
        // Held throughout, so none of them starts being used meanwhile.
        let using = self.using.lock().expect("using lock");
        let mut files = self.blobs.files().map_err(db)?;
        let mut total: u64 = files.iter().map(|f| f.2).sum();
        files.sort_by_key(|f| f.1);
        for (hash, _, size) in files {
            if total <= self.limit {
                break;
            }
            if using.contains_key(&hash) {
                continue;
            }
            self.blobs.remove(&hash).map_err(db)?;
            self.forget_opened(&hash);
            total -= size;
        }
        Ok(())
    }

    /// Delete every file, as when leaving the vault.
    pub fn clear(&self) -> Result<(), String> {
        for (hash, ..) in self.blobs.files().map_err(|e| e.to_string())? {
            self.blobs.remove(&hash).map_err(|e| e.to_string())?;
            self.forget_opened(&hash);
        }
        Ok(())
    }

    /// Delete the named copy of blob `hash`, unless another app has saved over it.
    fn forget_opened(&self, hash: &str) {
        let dir = self.opened.join(hash);
        for file in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            if file.metadata().is_ok_and(|m| m.permissions().readonly()) {
                let _ = std::fs::remove_file(file.path());
            }
        }
        // Only if it's empty.
        let _ = std::fs::remove_dir(&dir);
    }

    /// The copy of blob `hash`, at `blob`, called `name`, to open in another app.
    pub fn named(&self, hash: &str, blob: &Path, name: &str) -> Result<PathBuf, NoFile> {
        let dir = self.opened.join(hash);
        let path = dir.join(name);
        let _held = self.naming.lock().expect("naming lock");
        if !path.exists() {
            std::fs::create_dir_all(&dir).map_err(|e| io(&dir, e))?;
            // In place all at once, or not at all. It's read-only, as the blob is.
            let partly = dir.join(".partly");
            let _ = std::fs::remove_file(&partly);
            std::fs::copy(blob, &partly).map_err(|e| io(&partly, e))?;
            std::fs::rename(&partly, &path).map_err(|e| io(&path, e))?;
        }
        Ok(path)
    }
}
