//! IdealOS To-Do for the Mac: a Tauri window over [`core::Core`], which keeps the
//! to-dos in an IdealOS database and syncs them through the vault's backup server
//! (`docs/todo-sync-proposal.md`, phase 4).
//!
//! The window calls the commands below. A thread syncs every [`SYNC_EVERY`], and
//! [`SETTLE`] after a change made here; it tells the window `sync-status` after
//! each round, and `docs-changed` when one brought changes in.

pub mod core;

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use protocol::db::Doc;
use serde_json::{Map, Value};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::core::{Core, Keychain, Status};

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

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            let core = Arc::new(Core::open(&dir, Box::new(Keychain), allow_http())?);
            let (tx, rx) = mpsc::channel();
            app.manage(core.clone());
            app.manage(Kick(Mutex::new(tx.clone())));
            let handle = app.handle().clone();
            std::thread::spawn(move || syncing(handle, core, rx));
            // A round at start, to catch up.
            let _ = tx.send(());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![status, join, docs, create, update, delete, sync_now])
        .run(tauri::generate_context!())
        .expect("the To-Do app failed to start");
}
