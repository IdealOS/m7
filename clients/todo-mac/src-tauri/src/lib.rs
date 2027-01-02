//! Moxon Companion: a Tauri window over [`core::Core`], which keeps the to-dos
//! and notes in a Moxon database and syncs them through the vault's backup
//! server (`docs/companion-app.md`).
//!
//! The window calls the commands below. A thread syncs every [`SYNC_EVERY`], and
//! [`SETTLE`] after a change made here; it tells the window `sync-status` after
//! each round, and `docs-changed` when one brought changes in.
//!
//! On a Mac, [`control`] lends the mouse and keyboard to a device, and [`messages`] reads the
//! conversations in Messages that the user chooses.
//!
//! Files dropped on the window or the Dock icon, picked, or on an iPhone shared with the
//! app, are sent to the device
//! ([`send`]). Only this side sees where they are: the window can't name a file to send.
//! It's told `files-dragged` as some are dragged over it or added, and `sending-changed` when the
//! files on their way change.
//!
//! On an iPhone, the window says what the widgets show, and is told `widget-tap` when a
//! to-do is tapped in one ([`widget`]).
//!
//! The library's commands run off the main thread, as a download or a query may take a
//! while. Its pictures come through the `library:` scheme, which serves nothing but
//! blobs, named by their hashes, that are pictures.

pub mod cache;
#[cfg(target_os = "macos")]
pub mod control;
pub mod core;
pub mod feeds;
pub mod library;
mod link;
pub mod media;
#[cfg(target_os = "macos")]
mod menu;
#[cfg(target_os = "macos")]
pub mod messages;
#[cfg(target_os = "ios")]
mod pick;
#[cfg(target_os = "ios")]
mod preview;
pub mod send;
pub mod widget;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
#[cfg(target_os = "ios")]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use protocol::db::{DeletedDoc, Doc, SqlResult};
use serde_json::{Map, Value};
use tauri::http::{Method, Request, Response, StatusCode, header};
use tauri::{AppHandle, Emitter, Manager, State};
#[cfg(desktop)]
use tauri::{DragDropEvent, WindowEvent};

use crate::cache::{CACHE_BYTES, Want};
#[cfg(target_os = "macos")]
use crate::control::mac::{HandsOff, Mac};
#[cfg(target_os = "macos")]
use crate::control::{Change, Control, ControlStatus, Hands};
use crate::core::{Core, Keychain, MemorySecrets, Secrets, Splice, Spliced, Status};
use crate::feeds::{Feeds, Marks};
use crate::library::{Kind, Next, Page, ViewInfo};
#[cfg(target_os = "macos")]
use crate::messages::address_book::AddressBook;
#[cfg(target_os = "macos")]
use crate::messages::contacts::{Contacts, Nobody};
#[cfg(target_os = "macos")]
use crate::messages::hand::{Hand, MessagesApp, Still};
#[cfg(target_os = "macos")]
use crate::messages::link::{Relay, Status as MessagesStatus};
#[cfg(target_os = "macos")]
use crate::messages::share::{self, Sharing};
use crate::send::Outbox;
use crate::widget::Tap;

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

/// Leave the vault, and delete what's here of it. The window then starts afresh.
#[tauri::command]
async fn leave(webview: tauri::Webview, core: State<'_, Arc<Core>>, anyway: bool) -> Result<Status, String> {
    let status = aside(core, move |c| c.leave(anyway)).await?;
    // The library's pictures, which the web view may keep.
    widget::clear();
    if let Err(e) = webview.clear_all_browsing_data() {
        log::warn!("clearing the web view's data: {e}");
    }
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
    base: HashMap<String, String>,
) -> Result<Doc, String> {
    let doc = core.update_typed(&id, &patch, &base)?;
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
fn deleted_notes(core: State<Arc<Core>>) -> Result<Vec<DeletedDoc>, String> {
    core.deleted_notes()
}

#[tauri::command]
fn bring_back(core: State<Arc<Core>>, kick: State<Kick>, id: String) -> Result<Doc, String> {
    let doc = core.bring_back(&id)?;
    kick.send();
    Ok(doc)
}

#[tauri::command]
fn sync_now(kick: State<Kick>) {
    kick.send();
}

/// Run `f` where it may take its time.
async fn aside<T: Send + 'static>(
    core: State<'_, Arc<Core>>,
    f: impl FnOnce(&Core) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let core = core.inner().clone();
    tauri::async_runtime::spawn_blocking(move || f(&core)).await.map_err(|e| e.to_string())?
}

/// The library's documents of `kind`, a page at a time; with `within`, an album's photos
/// or a playlist's songs.
#[tauri::command]
async fn library(
    core: State<'_, Arc<Core>>,
    kind: Kind,
    within: Option<String>,
    next: Option<Next>,
) -> Result<Page, String> {
    aside(core, move |c| c.library(kind, within.as_deref(), &next.unwrap_or_default())).await
}

#[tauri::command]
async fn search_library(core: State<'_, Arc<Core>>, kind: Kind, text: String) -> Result<Vec<Doc>, String> {
    aside(core, move |c| c.search_library(kind, &text)).await
}

/// One document, for a query's row.
#[tauri::command]
async fn library_doc(core: State<'_, Arc<Core>>, id: String) -> Result<Option<Doc>, String> {
    aside(core, move |c| c.library_doc(&id)).await
}

#[tauri::command]
async fn views(core: State<'_, Arc<Core>>) -> Result<Vec<ViewInfo>, String> {
    aside(core, |c| c.views()).await
}

#[tauri::command]
async fn query(core: State<'_, Arc<Core>>, sql: String) -> Result<SqlResult, String> {
    aside(core, move |c| c.query(&sql)).await
}

/// The device's news feeds, and their items without the articles.
#[tauri::command]
async fn feeds(core: State<'_, Arc<Core>>) -> Result<Feeds, String> {
    aside(core, |c| c.feeds()).await
}

#[tauri::command]
async fn article(core: State<'_, Arc<Core>>, id: String) -> Result<Option<Value>, String> {
    aside(core, move |c| c.article(&id)).await
}

#[tauri::command]
fn subscribe(core: State<Arc<Core>>, kick: State<Kick>, url: String) -> Result<Doc, String> {
    let doc = core.subscribe(&url)?;
    kick.send();
    Ok(doc)
}

#[tauri::command]
fn unsubscribe(core: State<Arc<Core>>, kick: State<Kick>, id: String) -> Result<(), String> {
    core.unsubscribe(&id)?;
    kick.send();
    Ok(())
}

#[tauri::command]
async fn mark_items(
    core: State<'_, Arc<Core>>,
    kick: State<'_, Kick>,
    ids: Vec<String>,
    marks: Marks,
) -> Result<(), String> {
    aside(core, move |c| c.mark_items(&ids, marks)).await?;
    kick.send();
    Ok(())
}

/// How much of a document's file is here, as it downloads.
#[derive(Clone, serde::Serialize)]
struct FileProgress {
    id: String,
    done: u64,
    total: u64,
}

fn telling(app: &AppHandle, id: &str) -> impl FnMut(u64, u64) + use<> {
    let (app, id) = (app.clone(), id.to_owned());
    move |done, total| {
        let _ = app.emit("file-progress", FileProgress { id: id.clone(), done, total });
    }
}

/// Download what the window shows of a photo, large.
#[tauri::command]
async fn fetch_picture(app: AppHandle, core: State<'_, Arc<Core>>, id: String) -> Result<(), String> {
    aside(core, move |c| c.fetch_picture(&id, &mut telling(&app, &id))).await
}

/// Open a document's file in its Mac app, or show it in the Finder. On an iPhone, show it
/// in a preview over the app, which can share it.
#[tauri::command]
async fn open_file(
    app: AppHandle,
    core: State<'_, Arc<Core>>,
    id: String,
    in_finder: bool,
) -> Result<(), String> {
    aside(core, move |c| {
        let path = c.file_to_open(&id, &mut telling(&app, &id))?;
        open_path(&app, &path, in_finder)
    })
    .await
}

/// Open a web or email address in its own app.
#[tauri::command]
fn open_link(url: String) -> Result<(), String> {
    link::open(&url)
}

#[cfg(target_os = "ios")]
fn open_path(app: &AppHandle, path: &Path, _in_finder: bool) -> Result<(), String> {
    if preview::show(app, path)? {
        return Ok(());
    }
    let ext = path.extension().unwrap_or_default().to_string_lossy();
    Err(format!("An iPhone can't show this. It's a .{ext} file."))
}

#[cfg(not(target_os = "ios"))]
fn open_path(_app: &AppHandle, path: &Path, in_finder: bool) -> Result<(), String> {
    // The path starts with a slash, so it can't be taken for an option.
    let done = std::process::Command::new("/usr/bin/open")
        .args(in_finder.then_some("-R"))
        .arg(path)
        .output()
        .map_err(|e| format!("Couldn't open the file: {e}"))?;
    if done.status.success() {
        return Ok(());
    }
    log::warn!("open: {}", String::from_utf8_lossy(&done.stderr));
    let ext = path.extension().unwrap_or_default().to_string_lossy();
    Err(format!("No app on this Mac opened it. It's a .{ext} file."))
}

/// Sharing the mouse and keyboard with a device: how it stands. Only a Mac has these.
#[cfg(target_os = "macos")]
#[tauri::command]
fn control_status(control: State<Control>) -> ControlStatus {
    control.status()
}

#[cfg(target_os = "macos")]
#[tauri::command]
fn set_control(control: State<Control>, change: Change) -> Result<(), String> {
    control.set(&change)
}

/// Show the user where macOS lets this app have the mouse and keyboard.
#[cfg(target_os = "macos")]
#[tauri::command]
fn ask_for_control(control: State<Control>) {
    control.ask();
}

/// Sharing the Mac's messages: how it stands, and the conversations to choose from. Only a
/// Mac has these.
#[cfg(target_os = "macos")]
#[tauri::command]
async fn message_sharing(relay: State<'_, Arc<Relay>>) -> Result<MessagesStatus, String> {
    let relay = relay.inner().clone();
    tauri::async_runtime::spawn_blocking(move || relay.status()).await.map_err(|e| e.to_string())
}

#[cfg(target_os = "macos")]
#[tauri::command]
fn set_message_sharing(relay: State<Arc<Relay>>, change: share::Change) -> Result<(), String> {
    relay.set(change)
}

/// Show the user where macOS lets this app read them.
#[cfg(target_os = "macos")]
#[tauri::command]
fn ask_for_messages() {
    share::ask();
}

/// Have macOS ask whether this app may send with Messages, or show the user where to allow it.
#[cfg(target_os = "macos")]
#[tauri::command]
async fn ask_to_send(relay: State<'_, Arc<Relay>>) -> Result<(), String> {
    let relay = relay.inner().clone();
    tauri::async_runtime::spawn_blocking(move || relay.ask_to_send()).await.map_err(|e| e.to_string())
}

/// Have macOS ask whether this app may read the names in the user's contacts.
#[cfg(target_os = "macos")]
#[tauri::command]
fn ask_for_names(relay: State<Arc<Relay>>) {
    relay.ask_for_names();
}

/// Lend the Mac's mouse and keyboard as the user left it, telling the window
/// `control-status`.
#[cfg(target_os = "macos")]
fn start_control(app: &AppHandle, core: Arc<Core>) -> Control {
    let (main, window) = (app.clone(), app.clone());
    let hands: Box<dyn Hands> = match hands_off() {
        true => Box::new(HandsOff),
        false => Box::new(Mac::new(Box::new(move |f| {
            let _ = main.run_on_main_thread(f);
        }))),
    };
    Control::start(core, hands, Box::new(control::find), send::this_device(), move |status| {
        let _ = window.emit("control-status", status);
    })
}

#[tauri::command]
async fn sending(core: State<'_, Arc<Core>>) -> Result<Outbox, String> {
    aside(core, |c| c.sending()).await
}

/// Stop sending a file, or put away one the device couldn't import.
#[tauri::command]
fn stop_sending(core: State<Arc<Core>>, kick: State<Kick>, id: String) -> Result<(), String> {
    core.stop_sending(&id)?;
    kick.send();
    Ok(())
}

#[tauri::command]
fn clear_refused(core: State<Arc<Core>>) {
    core.clear_refused();
}

/// Where to pick files from. Only an iPhone keeps its photos apart.
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum PickFrom {
    Photos,
    Files,
}

/// Ask which files to send, and send them. Done once there's nothing left to fetch.
#[tauri::command]
async fn pick_files(app: AppHandle, from: PickFrom) -> Result<(), String> {
    #[cfg(desktop)]
    {
        use tauri_plugin_dialog::DialogExt;
        let every: Vec<&str> =
            protocol::import::EXTENSIONS.iter().flat_map(|(_, all)| *all).copied().collect();
        let (tx, rx) = mpsc::channel();
        let asked = app.dialog().file().add_filter("Files your device imports", &every);
        asked.pick_files(move |picked| drop(tx.send(picked)));
        let picked = tauri::async_runtime::spawn_blocking(move || rx.recv().ok().flatten()).await;
        let picked = picked.ok().flatten().unwrap_or_default();
        let _ = from;
        send_files(&app, picked.into_iter().filter_map(|p| p.into_path().ok()).collect(), Vec::new());
    }
    #[cfg(target_os = "ios")]
    {
        // Each time a folder of its own: iOS may still be fetching for the last.
        static TIMES: AtomicUsize = AtomicUsize::new(0);
        let time = TIMES.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("picked-{}-{time}", std::process::id()));
        let asker = app.clone();
        let picked = tauri::async_runtime::spawn_blocking(move || pick::pick(&asker, from, dir));
        let (mut paths, mut refused) = (Vec::new(), Vec::new());
        for file in picked.await.map_err(|e| e.to_string())?? {
            match file {
                Ok(path) => paths.push(path),
                Err(why) => refused.push(why),
            }
        }
        send_files(&app, paths, refused);
    }
    Ok(())
}

/// Files were added since the window last asked. It asks as it opens: files dropped on the
/// Dock icon to start the app come before it hears `files-dragged`.
#[derive(Default)]
struct Added(AtomicBool);

#[tauri::command]
fn files_added(added: State<Added>) -> bool {
    added.0.swap(false, Ordering::Relaxed)
}

/// Have the widgets show `tasks`. Only an iPhone has them.
#[tauri::command]
fn show_in_widgets(tasks: String) -> Result<(), String> {
    widget::show(&tasks)
}

/// What was tapped in a widget, until the window asks for it. Like [`Added`], it may be
/// what started the app.
#[derive(Default)]
struct Tapped(Mutex<Option<Tap>>);

#[tauri::command]
fn widget_tap(tapped: State<Tapped>) -> Option<Tap> {
    tapped.0.lock().expect("tapped lock").take()
}

/// Copy the files at `paths` into the outbox and send them, out of the way. `refused` says
/// why others can't be.
fn send_files(app: &AppHandle, paths: Vec<PathBuf>, refused: Vec<String>) {
    let none = paths.is_empty() && refused.is_empty();
    if !none {
        app.state::<Added>().0.store(true, Ordering::Relaxed);
    }
    let _ = app.emit("files-dragged", if none { "gone" } else { "added" });
    if none {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        app.state::<Arc<Core>>().send_files(&paths, refused);
        #[cfg(target_os = "ios")]
        pick::discard(&paths);
        let _ = app.emit("sending-changed", ());
        app.state::<Kick>().send();
    });
}

/// Tell the window of a tap in a widget.
#[cfg(target_os = "ios")]
fn tell_tap(app: &AppHandle, tap: Tap) {
    *app.state::<Tapped>().0.lock().expect("tapped lock") = Some(tap);
    let _ = app.emit("widget-tap", ());
}

/// Answer `library://localhost/HASH` with the picture.
fn picture(core: &Core, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    let refuse = |status: StatusCode| {
        let answer = Response::builder().status(status).header(header::CACHE_CONTROL, "no-store");
        answer.body(Vec::new()).expect("a response")
    };
    if request.method() != Method::GET {
        return refuse(StatusCode::METHOD_NOT_ALLOWED);
    }
    let hash = request.uri().path().trim_start_matches('/');
    match core.picture(hash, Want::Shown) {
        Ok((mime, bytes)) => Response::builder()
            .header(header::CONTENT_TYPE, mime)
            .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
            // A blob never changes.
            .header(header::CACHE_CONTROL, "private, max-age=31536000, immutable")
            .body(bytes)
            .expect("a response"),
        Err(e) => {
            log::debug!("picture {hash}: {e}");
            refuse(StatusCode::NOT_FOUND)
        }
    }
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
            Ok(last) if last.changed > 0 || last.files > 0 => {
                let _ = app.emit("docs-changed", ());
            }
            Ok(_) => {}
            Err(e) => log::warn!("sync: {e}"),
        }
        let _ = app.emit("sync-status", core.status());
        // Not in the way of the next round: a video may take minutes. Asked again by
        // that round, an upload still going carries on alone.
        let (app, core) = (app.clone(), core.clone());
        std::thread::spawn(move || {
            let _ = app.emit("sending-changed", ());
            if let Err(e) = core.upload() {
                log::warn!("sending files: {e}");
            }
            let _ = app.emit("sending-changed", ());
        });
    }
}

/// Whether an `http:` backup server is allowed: only in a debug build started with
/// `MOXON_TODO_ALLOW_HTTP=1`, to try the app against `examples/test-vault.rs`.
/// Release builds always refuse one.
fn allow_http() -> bool {
    cfg!(debug_assertions) && std::env::var("MOXON_TODO_ALLOW_HTTP").is_ok_and(|v| v == "1")
}

/// Leave the mouse and keyboard alone, and share nothing but the connection: only in a
/// debug build started with `MOXON_TODO_HANDS_OFF=1`.
#[cfg(target_os = "macos")]
fn hands_off() -> bool {
    cfg!(debug_assertions) && std::env::var("MOXON_TODO_HANDS_OFF").is_ok_and(|v| v == "1")
}

/// A folder to keep a throwaway database in, and no Keychain: only in a debug build
/// started with `MOXON_TODO_DIR`, to try the app apart from your own data. The
/// vault's keys are then in memory, so it forgets the vault when it quits.
fn throwaway_dir() -> Option<PathBuf> {
    if !cfg!(debug_assertions) {
        return None;
    }
    std::env::var_os("MOXON_TODO_DIR").filter(|d| !d.is_empty()).map(PathBuf::from)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_dialog::init()).on_window_event(|window, event| {
        let WindowEvent::DragDrop(event) = event else { return };
        let app = window.app_handle();
        match event {
            DragDropEvent::Enter { .. } => drop(app.emit("files-dragged", "over")),
            DragDropEvent::Drop { paths, .. } => send_files(app, paths.clone(), Vec::new()),
            DragDropEvent::Leave => drop(app.emit("files-dragged", "gone")),
            _ => {}
        }
    });
    // Dropped on the Dock icon, or shared from another app, to start this one: the system
    // tells of them before `setup`.
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    let mut early: Vec<PathBuf> = Vec::new();
    #[cfg(target_os = "ios")]
    let mut early_tap: Option<Tap> = None;
    builder
        .register_asynchronous_uri_scheme_protocol("library", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn_blocking(move || {
                responder.respond(picture(app.state::<Arc<Core>>().inner(), &request));
            });
        })
        .setup(|app| {
            #[cfg(target_os = "macos")]
            menu::set(app)?;
            let (dir, cache, secrets): (_, _, Box<dyn Secrets>) = match throwaway_dir() {
                Some(dir) => (dir.clone(), dir.join("cache"), Box::new(MemorySecrets::default())),
                None => (app.path().app_data_dir()?, app.path().app_cache_dir()?, Box::new(Keychain)),
            };
            let core =
                Arc::new(Core::open(&dir, (&cache.join("library"), CACHE_BYTES), secrets, allow_http())?);
            let (tx, rx) = mpsc::channel();
            app.manage(core.clone());
            app.manage(Added::default());
            app.manage(Tapped::default());
            app.manage(Kick(Mutex::new(tx.clone())));
            #[cfg(target_os = "macos")]
            app.manage(start_control(app.handle(), core.clone()));
            #[cfg(target_os = "macos")]
            {
                // A trial has messages of its own, or none, and no contacts: never the user's.
                type Friends = (Option<PathBuf>, Box<dyn Contacts>, Arc<dyn Hand>);
                let (messages, contacts, hand): Friends = match throwaway_dir() {
                    Some(dir) => (Some(dir.join("chat.db")), Box::new(Nobody), Arc::new(Still)),
                    None => (
                        messages::default_path(),
                        Box::new(AddressBook::default()),
                        Arc::new(MessagesApp::default()),
                    ),
                };
                let window = app.handle().clone();
                app.manage(Arc::new(Relay::start(
                    core.clone(),
                    Sharing::open(messages, contacts, &dir),
                    hand,
                    Box::new(control::find),
                    send::this_device(),
                    move || {
                        let _ = window.emit("message-sharing", ());
                    },
                )));
            }
            let handle = app.handle().clone();
            std::thread::spawn(move || syncing(handle, core, rx));
            // A round at start, to catch up.
            let _ = tx.send(());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            status,
            join,
            leave,
            types,
            docs,
            notes,
            create,
            update,
            splice,
            delete,
            deleted_notes,
            bring_back,
            sync_now,
            library,
            search_library,
            library_doc,
            views,
            query,
            feeds,
            article,
            subscribe,
            unsubscribe,
            mark_items,
            fetch_picture,
            open_file,
            open_link,
            #[cfg(target_os = "macos")]
            control_status,
            #[cfg(target_os = "macos")]
            set_control,
            #[cfg(target_os = "macos")]
            ask_for_control,
            #[cfg(target_os = "macos")]
            message_sharing,
            #[cfg(target_os = "macos")]
            set_message_sharing,
            #[cfg(target_os = "macos")]
            ask_for_messages,
            #[cfg(target_os = "macos")]
            ask_to_send,
            #[cfg(target_os = "macos")]
            ask_for_names,
            sending,
            stop_sending,
            clear_refused,
            pick_files,
            files_added,
            show_in_widgets,
            widget_tap
        ])
        .build(tauri::generate_context!())
        .expect("the Companion app failed to start")
        .run(move |_app, _event| {
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            match _event {
                // Dropped on the Dock icon, or shared from another app.
                tauri::RunEvent::Opened { urls } => {
                    #[cfg(target_os = "ios")]
                    if let Some(tap) = urls.iter().find_map(widget::tap) {
                        match _app.try_state::<Kick>() {
                            Some(_) => tell_tap(_app, tap),
                            None => early_tap = Some(tap),
                        }
                        return;
                    }
                    let paths = urls.iter().filter_map(|u| u.to_file_path().ok());
                    if _app.try_state::<Kick>().is_some() {
                        send_files(_app, paths.collect(), Vec::new());
                    } else {
                        early.extend(paths);
                    }
                }
                tauri::RunEvent::Ready => {
                    if !early.is_empty() {
                        send_files(_app, std::mem::take(&mut early), Vec::new());
                    }
                    #[cfg(target_os = "ios")]
                    if let Some(tap) = early_tap.take() {
                        tell_tap(_app, tap);
                    }
                }
                #[cfg(target_os = "macos")]
                tauri::RunEvent::Exit => _app.state::<Control>().stop(),
                _ => {}
            }
        });
}
