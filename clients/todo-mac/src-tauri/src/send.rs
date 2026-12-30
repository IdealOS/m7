//! Files sent to the device: dropped on the window or the Dock icon, picked, or shared with
//! the app on an iPhone.
//!
//! A file is copied into the outbox, a folder of blobs beside the database, and a
//! `SentFile` document says it's on its way. Sync brings the document to the device, and
//! [`Core::upload`] puts the file on the backup server for it. The device imports it as it
//! would from a USB drive and deletes the document, so one that has gone has arrived; one
//! it can't import comes back with an `error` (backupd's `incoming.rs`). The outbox keeps
//! a file until then.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use backupd::offsite::files;
use backupd::offsite::run::Source;
use backupd::offsite::state::State;
use db::Blobs;
use protocol::db::{Doc, MAX_BLOB_BYTES};
use protocol::import::{Kind, MAX_IMPORT_FILE_BYTES, kind_of};
use serde::Serialize;
use serde_json::{Value, json};

use crate::core::{Core, ORIGIN, SENT_FILE};

/// A file on its way to the device.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Sending {
    pub id: String,
    pub name: String,
    pub size: u64,
    /// When it was added (ms).
    pub at: i64,
    /// It's on the backup server: the device's turn.
    pub uploaded: bool,
    /// Why the device couldn't import it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The files on their way, and what went wrong.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Outbox {
    pub files: Vec<Sending>,
    /// Why files that were just added weren't, until they're cleared or others are added.
    pub refused: Vec<String>,
    /// Why the last upload failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

fn blob(doc: &Doc) -> Option<&str> {
    doc.data.get("blob")?.get("$blob")?.as_str()
}

fn text<'a>(doc: &'a Doc, field: &str) -> Option<&'a str> {
    doc.data.get(field).and_then(Value::as_str)
}

impl Core {
    /// Send the files at `paths`. [`Outbox::refused`] says why any couldn't be, after
    /// `refused`, those there was no file for.
    pub fn send_files(&self, paths: &[PathBuf], refused: Vec<String>) {
        *self.refused.lock().expect("refused lock") = refused;
        for path in paths {
            if let Err(why) = self.send_file(path) {
                self.refused.lock().expect("refused lock").push(why);
            }
        }
    }

    pub fn clear_refused(&self) {
        self.refused.lock().expect("refused lock").clear();
    }

    /// Send the file at `path`: a kind the device imports, or it's refused here.
    fn send_file(&self, path: &Path) -> Result<(), String> {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let about = std::fs::metadata(path).map_err(|e| format!("Couldn't read {name}: {e}"))?;
        if !about.is_file() {
            return Err(format!("{name} is a folder. Add the files in it instead."));
        }
        if kind_of(&name) == Kind::Other {
            return Err(format!(
                "{name} isn't a kind of file your device imports: photos, PDFs, music, videos and text."
            ));
        }
        let most = MAX_IMPORT_FILE_BYTES.min(MAX_BLOB_BYTES);
        if about.len() == 0 || about.len() > most {
            let why = if about.len() == 0 { "is empty".into() } else { format!("is over {} MB", most >> 20) };
            return Err(format!("{name} {why}, so it wasn't added."));
        }
        // Held until the document refers to the file, or it might be tidied away.
        let _held = self.outbox.lock().expect("outbox lock");
        let mut file = std::fs::File::open(path).map_err(|e| format!("Couldn't read {name}: {e}"))?;
        let (hash, size) = self
            .outgoing_files()?
            .write(&mut file, most)
            .map_err(|e| format!("Couldn't copy {name}: {e}"))?;
        let data = json!({"name": name, "blob": {"$blob": hash}, "size": size, "from": this_device()});
        let mut store = self.store.lock().expect("store lock");
        store
            .add_blob(&hash, size)
            .and_then(|_| store.create(SENT_FILE, data.as_object().expect("an object"), ORIGIN))
            .map(|_| ())
            .map_err(|e| format!("Couldn't add {name}: {e}"))
    }

    /// The files on their way, the newest first.
    pub fn sending(&self) -> Result<Outbox, String> {
        let docs = self.sent_docs()?;
        let problem = self.upload_problem.lock().expect("problem lock").clone();
        let refused = self.refused.lock().expect("refused lock").clone();
        if docs.is_empty() {
            return Ok(Outbox { refused, ..Outbox::default() });
        }
        let record = State::open(&self.file_record()).map_err(|e| e.to_string())?;
        let mut files = Vec::new();
        for d in &docs {
            let uploaded = blob(d).map(|h| record.file(h)).transpose().map_err(|e| e.to_string())?;
            files.push(Sending {
                id: d.id.clone(),
                name: text(d, "name").unwrap_or("Untitled").to_owned(),
                size: d.data.get("size").and_then(Value::as_u64).unwrap_or(0),
                at: d.created,
                uploaded: uploaded.flatten().is_some(),
                error: text(d, "error").map(str::to_owned),
            });
        }
        files.sort_by(|a, b| (b.at, &b.id).cmp(&(a.at, &a.id)));
        Ok(Outbox { files, refused, problem })
    }

    /// Stop sending a file, or put away one the device couldn't import.
    pub fn stop_sending(&self, id: &str) -> Result<(), String> {
        let mut store = self.store.lock().expect("store lock");
        let doc = store.get(id).map_err(|e| e.to_string())?;
        if doc.doc_type != SENT_FILE {
            return Err("That isn't a file being sent.".into());
        }
        store.delete(id, ORIGIN).map(|_| ()).map_err(|e| e.to_string())
    }

    /// Put the files on their way on the backup server, and tidy the outbox. True if
    /// there was anything to do. Another upload running: nothing.
    pub fn upload(&self) -> Result<bool, String> {
        let Ok(_uploading) = self.uploading.try_lock() else { return Ok(false) };
        let outbox = self.outgoing_files()?;
        let sending = !self.sent_docs()?.is_empty();
        let mut result = Ok(0);
        if sending {
            let (vault, client) = {
                let keys = self.keys.lock().expect("keys lock");
                let Some(k) = keys.as_ref() else { return Ok(false) };
                (k.vault.clone(), k.client(0))
            };
            let database = self.database();
            let source = Source { db: &database, blobs: outbox.dir(), passwords: None };
            result = State::open(&self.file_record())
                .and_then(|mut state| files::share(&source, &vault, &client, &mut state))
                .map_err(|e| e.to_string());
        }
        *self.upload_problem.lock().expect("problem lock") = result.as_ref().err().cloned();
        let tidied = self.tidy(&outbox)?;
        result.map(|sent| sent > 0 || tidied)
    }

    /// Delete the files no document sends any more. True if there were any.
    fn tidy(&self, outbox: &Blobs) -> Result<bool, String> {
        let _held = self.outbox.lock().expect("outbox lock");
        let docs = self.sent_docs()?;
        let wanted: HashSet<&str> = docs.iter().filter_map(blob).collect();
        let mut any = false;
        for (hash, ..) in outbox.files().map_err(|e| e.to_string())? {
            if !wanted.contains(hash.as_str()) {
                outbox.remove(&hash).map_err(|e| e.to_string())?;
                any = true;
            }
        }
        Ok(any)
    }

    fn outgoing_files(&self) -> Result<Blobs, String> {
        Blobs::new(self.outbox_dir()).map_err(|e| e.to_string())
    }

    fn sent_docs(&self) -> Result<Vec<Doc>, String> {
        self.all(&[SENT_FILE])
    }
}

/// What this iPhone is called, for the documents its files become: iOS keeps the name its
/// user gave it to itself.
#[cfg(target_os = "ios")]
pub fn this_device() -> String {
    "iPhone".into()
}

/// What this Mac is called, for the documents its files become.
#[cfg(not(target_os = "ios"))]
pub fn this_device() -> String {
    let name = std::process::Command::new("/usr/sbin/scutil").args(["--get", "ComputerName"]).output();
    let name = name.ok().filter(|o| o.status.success()).and_then(|o| String::from_utf8(o.stdout).ok());
    let name = name.map(|n| n.trim().chars().take(100).collect::<String>()).filter(|n| !n.is_empty());
    name.unwrap_or_else(|| "My Mac".into())
}
