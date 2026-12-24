//! Ideal OS Companion: a Tauri window over [`core::Core`], which keeps the to-dos
//! and notes in an IdealOS database and syncs them through the vault's backup
//! server (`docs/companion-app.md`).
//!
//! The window calls the commands below. A thread syncs every [`SYNC_EVERY`], and
//! [`SETTLE`] after a change made here; it tells the window `sync-status` after
//! each round, and `docs-changed` when one brought changes in.

pub mod core;

use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use protocol::db::Doc;
use serde_json::{Map, Value};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::core::{Core, Keychain, MemorySecrets, Secrets, Splice, Spliced, Status};

/// How often it syncs.
pub const SYNC_EVERY: Duration = Duration::from_secs(60);
/// How long after a change here it syncs, so a burst of edits goes up together.
pub const SETTLE: Duration = Duration::from_secs(2);

/// Wakes the sync thread.
struct Kick(Mutex<Sender<()>>);

impl Kick {
    fn send(&self) {
        let _ = self.0.lock().expect("kick lock").send(());
    }
}

#[tauri::command]
fn status(core: State<Arc<Core>>) -> Status {
    core.status()
}

#[tauri::command]
fn join(
    core: State<Arc<Core>>,
    kick: State<Kick>,
    server: String,
    invite: String,
    recovery_code: String,
    name: String,
) -> Result<Status, String> {
    let status = core.join(&server, &invite, &recovery_code, &name)?;
    kick.send();
    Ok(status)
}

#[tauri::command]
fn docs(core: State<Arc<Core>>) -> Result<Vec<Doc>, String> {
    core.docs()
}

/// The document types this build syncs: the window has no notes without theirs.
#[tauri::command]
fn types() -> &'static [&'static str] {
    core::TYPES
}

#[tauri::command]
fn notes(core: State<Arc<Core>>) -> Result<Vec<Doc>, String> {
    core.notes()
}

#[tauri::command]
fn splice(core: State<Arc<Core>>, kick: State<Kick>, edit: Splice) -> Result<Spliced, String> {
    let done = core.splice(&edit)?;
    if done.applied {
        kick.send();
    }
    Ok(done)
}

#[tauri::command]
fn create(
    core: State<Arc<Core>>,
    kick: State<Kick>,
    doc_type: String,
    data: Map<String, Value>,
) -> Result<Doc, String> {
    let doc = core.create(&doc_type, &data)?;
    kick.send();
    Ok(doc)
}

#[tauri::command]
fn update(
    core: State<Arc<Core>>,
    kick: State<Kick>,
    id: String,
    patch: Map<String, Value>,
) -> Result<Doc, String> {
    let doc = core.update(&id, &patch)?;
    kick.send();
    Ok(doc)
}

#[tauri::command]
fn delete(core: State<Arc<Core>>, kick: State<Kick>, id: String) -> Result<(), String> {
    core.delete(&id)?;
    kick.send();
    Ok(())
}

#[tauri::command]
fn sync_now(kick: State<Kick>) {
    kick.send();
}

/// Sync every [`SYNC_EVERY`], and [`SETTLE`] after each kick, telling the window.
fn syncing(app: AppHandle, core: Arc<Core>, kicks: mpsc::Receiver<()>) {
    loop {
        match kicks.recv_timeout(SYNC_EVERY) {
            // Let a burst of changes settle, then go.
            Ok(()) => {
                std::thread::sleep(SETTLE);
                while kicks.try_recv().is_ok() {}
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if !core.status().joined {
            continue;
        }
        let _ = app.emit("sync-status", core.status());
        match core.sync() {
            Ok(last) if last.changed > 0 => {
                let _ = app.emit("docs-changed", ());
            }
            Ok(_) => {}
            Err(e) => log::warn!("sync: {e}"),
        }
        let _ = app.emit("sync-status", core.status());
    }
}

/// Whether an `http:` backup server is allowed: only in a debug build started with
/// `IDEALOS_TODO_ALLOW_HTTP=1`, to try the app against `examples/test-vault.rs`.
/// Release builds always refuse one.
fn allow_http() -> bool {
    cfg!(debug_assertions) && std::env::var("IDEALOS_TODO_ALLOW_HTTP").is_ok_and(|v| v == "1")
}

/// A folder to keep a throwaway database in, and no Keychain: only in a debug build
/// started with `IDEALOS_TODO_DIR`, to try the app apart from your own data. The
/// vault's keys are then in memory, so it forgets the vault when it quits.
fn throwaway_dir() -> Option<PathBuf> {
    if !cfg!(debug_assertions) {
        return None;
    }
    std::env::var_os("IDEALOS_TODO_DIR").filter(|d| !d.is_empty()).map(PathBuf::from)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let (dir, secrets): (_, Box<dyn Secrets>) = match throwaway_dir() {
                Some(dir) => (dir, Box::new(MemorySecrets::default())),
                None => (app.path().app_data_dir()?, Box::new(Keychain)),
            };
            let core = Arc::new(Core::open(&dir, secrets, allow_http())?);
            let (tx, rx) = mpsc::channel();
            app.manage(core.clone());
            app.manage(Kick(Mutex::new(tx.clone())));
            let handle = app.handle().clone();
            std::thread::spawn(move || syncing(handle, core, rx));
            // A round at start, to catch up.
            let _ = tx.send(());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            status, join, types, docs, notes, create, update, splice, delete, sync_now
        ])
        .run(tauri::generate_context!())
        .expect("the Companion app failed to start");
}
