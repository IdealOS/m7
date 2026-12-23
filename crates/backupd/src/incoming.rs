//! Files the user sent this device from another computer (the Companion app).
//!
//! The app puts the file on the backup server and makes a [`TYPE`] document of it,
//! which sync brings here. After each round this downloads the files of those that
//! came, has importd import them as it would from a USB drive, and deletes their
//! documents, which tells the app that they arrived. A file that can't be imported
//! keeps its document, with why in its `error`. Anything else that goes wrong (no
//! network, an import already running) is tried again after the next round.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use bus_client::{CallError, Client};
use protocol::BusError;
use protocol::bus::code as bus_code;
use protocol::db::{self, Doc, DocsResult};
use protocol::import;
use serde_json::{Value, json};

use crate::offsite::{self, files, state::State};

/// The type of the document that says a file is on its way.
pub const TYPE: &str = "SentFile";
/// How long importd may take over one file.
const IMPORT_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Why a file wasn't imported.
#[derive(Debug)]
enum Failed {
    /// It never will be: the user is told this.
    ForGood(String),
    /// It may be another time.
    ForNow(String),
}

/// What a [`TYPE`] document says.
struct Sent {
    doc: String,
    name: String,
    blob: String,
    from: String,
}

impl Sent {
    /// `None` for one that failed before.
    fn read(doc: &Doc) -> Option<Sent> {
        let text = |field: &str| doc.data.get(field).and_then(Value::as_str).filter(|s| !s.trim().is_empty());
        if text("error").is_some() {
            return None;
        }
        Some(Sent {
            doc: doc.id.clone(),
            name: text("name")?.to_owned(),
            blob: doc.data.get("blob")?.get("$blob")?.as_str()?.to_owned(),
            from: text("from").unwrap_or("Another computer").to_owned(),
        })
    }
}

/// Take in the files that were sent. `record` is the offsite record, and `dir` a
/// directory of this module's own for what's downloaded. Returns how many documents
/// it changed, which another round of sync tells the other computer of.
pub async fn take_in(bus: &Client, keys: offsite::Keys, record: &Path, dir: &Path) -> Result<usize, String> {
    // Those refused before are among them, and mustn't crowd out the rest.
    let all = json!({"type": TYPE, "limit": db::MAX_QUERY_LIMIT});
    let found = bus.request(db::SERVICE, db::method::QUERY, all).await;
    let found: DocsResult =
        serde_json::from_value(found.map_err(|e| format!("db: {e}"))?).map_err(|e| format!("db: {e}"))?;
    let sent: Vec<Sent> = found.docs.iter().filter_map(Sent::read).collect();
    if sent.is_empty() {
        // Also what a download cut short left.
        return match std::fs::remove_dir_all(dir) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", dir.display())),
            _ => Ok(0),
        };
    }
    let keys = Arc::new(keys);
    let mut changed = 0;
    for file in &sent {
        let (method, params) = match one(bus, &keys, record, dir, file).await {
            Ok(false) => continue, // on its way to the server yet
            Ok(true) => {
                log::info!("backupd: imported a file sent from another computer");
                (db::method::DELETE, json!({"id": file.doc}))
            }
            Err(Failed::ForGood(why)) => {
                log::warn!("backupd: a file sent from another computer can't be imported: {why}");
                (db::method::UPDATE, json!({"id": file.doc, "patch": {"error": why}}))
            }
            Err(Failed::ForNow(why)) => {
                log::warn!("backupd: a file sent from another computer has to wait: {why}");
                continue;
            }
        };
        bus.request(db::SERVICE, method, params).await.map_err(|e| format!("db: {e}"))?;
        changed += 1;
    }
    Ok(changed)
}

/// Download one file, unless an earlier try did, and import it. False if no device has
/// told where it is.
async fn one(
    bus: &Client,
    keys: &Arc<offsite::Keys>,
    record: &Path,
    dir: &Path,
    file: &Sent,
) -> Result<bool, Failed> {
    let (keys, record, dir, hash) = (keys.clone(), record.to_owned(), dir.to_owned(), file.blob.clone());
    let downloaded = tokio::task::spawn_blocking(move || {
        let local = |e: ::db::Error| Failed::ForNow(e.to_string());
        let kept = ::db::Blobs::new(&dir).map_err(local)?;
        let path = kept.path(&hash).map_err(|e| Failed::ForGood(e.to_string()))?;
        if !path.exists() {
            let state = State::open(&record).map_err(failed)?;
            if !files::fetch(&keys.vault, &keys.client(0), &state, &kept, &hash).map_err(failed)? {
                return Ok(None);
            }
        }
        let opened = std::fs::File::open(&path).map_err(|e| Failed::ForNow(e.to_string()))?;
        Ok(Some((opened, path)))
    })
    .await
    .map_err(|e| Failed::ForNow(e.to_string()))??;
    let Some((opened, path)) = downloaded else { return Ok(false) };
    let params = json!(import::OpenFileParams { name: file.name.clone(), from: file.from.clone() });
    let answer = bus
        .request_with(
            import::SERVICE,
            import::method::IMPORT_FILE,
            params,
            vec![opened.into()],
            Some(IMPORT_TIMEOUT),
        )
        .await;
    let result = match answer {
        Ok(_) => Ok(true),
        // What it says of a file it can't read, and of a kind it doesn't import.
        Err(CallError::Bus(BusError { code, message, .. }))
            if code == bus_code::BAD_REQUEST || code == import::code::UNREACHABLE =>
        {
            Err(Failed::ForGood(message))
        }
        Err(e) => Err(Failed::ForNow(format!("import: {e}"))),
    };
    if !matches!(result, Err(Failed::ForNow(_))) {
        let _ = std::fs::remove_file(path);
    }
    result
}

fn failed(e: offsite::Error) -> Failed {
    match e {
        offsite::Error::Damaged { .. } => Failed::ForGood("It arrived damaged. Send it again.".into()),
        e => Failed::ForNow(e.to_string()),
    }
}
