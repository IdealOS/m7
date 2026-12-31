//! Reading an installed app's source as the Inspector does on a device, with no
//! devd: `inspect_source` through the real broker, permd, dbd and the
//! compositor's bus bridge. Only an app granted `inspect` gets it, and what it
//! gets is the source of the app whose window it names.

use std::path::{Path, PathBuf};
use std::time::Duration;

use app_host::install::{self, Manifest};
use bus_client::{CallError, Client};
use busd::testing::TestBus;
use compositor::bus;
use compositor::desktop::Desktop;
use protocol::scene::{InspectSourceResult, NO_SOURCE};
use serde_json::{Value, json};

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const NOTES: &str = "org.example.notes";
const OLD: &str = "org.example.old";
const INSPECTOR: &str = "org.moxon-os.inspector";
const MAIN: &str = "apps/notes/src/main.ts";

/// Install app `id`, its code the file `name` holding `text`.
async fn install(tool: &Client, dir: &Path, id: &str, name: &str, text: &str) {
    let folder = dir.join(id);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(name), text).unwrap();
    let manifest: Manifest = serde_json::from_value(json!({"id": id, "name": id, "version": "1.0"})).unwrap();
    install::install(tool, &manifest, &folder.join(name)).await.unwrap();
}

/// Open a window as `app`, keeping it open: its id.
async fn window(app: &Client) -> u64 {
    let params = json!({"title": "Test", "width": 200, "height": 100});
    let mut parts = app.request_stream("compositor", "open_window", params).await.unwrap();
    let opened: Value = parts.next().await.unwrap().unwrap();
    tokio::spawn(async move { while parts.next().await.is_some() {} });
    opened["window"].as_u64().unwrap()
}

async fn source(app: &Client, params: Value) -> Result<InspectSourceResult, CallError> {
    let r = app.request("compositor", "inspect_source", params).await?;
    Ok(serde_json::from_value(r).unwrap())
}

#[tokio::test]
async fn only_an_inspector_reads_an_installed_apps_source() {
    let dir = Dir(std::env::temp_dir().join(format!("ah-source-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let socket = dir.0.join("bus.sock");
    let test_bus = TestBus::start(&socket, Box::new(busd::policy::Grants::new())).await;
    let perm = test_bus.system().await;
    perm.claim("perm").await.unwrap();
    tokio::spawn(permd::serve(perm, permd::Store::open(&dir.0.join("grants.db")).unwrap()));
    let db = test_bus.system().await;
    db.claim("db").await.unwrap();
    let db_path = dir.0.join("db.sqlite");
    tokio::spawn(dbd::serve(db, db::Store::open(&db_path).unwrap(), dbd::Config::beside(&db_path)));
    let connect = move || bus::connect_with(Some(socket), || {});
    let bridge = tokio::task::spawn_blocking(connect).await.unwrap().expect("the compositor reached the bus");
    // A headless desktop, answering what the bus brings.
    std::thread::spawn(move || {
        let mut desktop = Desktop::new(1280.0, 800.0);
        loop {
            for call in bridge.calls().collect::<Vec<_>>() {
                bridge.send(desktop.call(call));
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    });

    let tool = test_bus.system().await;
    let sources = json!({"entry": MAIN, "imports": {}, "assets": {}, "files": {
        MAIN: "hello();\n", "sdk/src/index.ts": "export {};\n"}});
    install(&tool, &dir.0, NOTES, "sources.json", &sources.to_string()).await;
    install(&tool, &dir.0, OLD, "app.js", "hello();").await;
    let (notes, old, stray) =
        (test_bus.app(NOTES).await, test_bus.app(OLD).await, test_bus.app("org.example.stray").await);
    let (notes_window, old_window, stray_window) =
        (window(&notes).await, window(&old).await, window(&stray).await);
    let inspector = test_bus.app(INSPECTOR).await;

    // Before it's granted `inspect`, and for any app without it, nothing.
    for app in [&inspector, &notes, &stray] {
        let e = source(app, json!({"window": notes_window, "file": MAIN})).await.unwrap_err();
        assert_eq!(e.code(), "permission_denied", "{e}");
    }
    let rules = json!([{"capability": "inspect"}]);
    tool.request("perm", "grant", json!({"app": INSPECTOR, "rules": rules})).await.unwrap();
    // The compositor follows permd's publish; give it a moment.
    let mut list = Err(CallError::Disconnected);
    for _ in 0..100 {
        list = source(&inspector, json!({"window": notes_window})).await;
        if list.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let list = list.unwrap();
    assert_eq!((list.app.as_str(), list.entry.as_str(), &list.text), (NOTES, MAIN, &None));
    assert_eq!(list.files, [MAIN, "sdk/src/index.ts"]);
    let one = source(&inspector, json!({"window": notes_window, "file": MAIN})).await.unwrap();
    assert_eq!(one.text.as_deref(), Some("hello();\n"));

    // Only the files it was installed with; an old bundle or an app not installed says why not.
    for (window, file, code) in [
        (notes_window, Some("../../etc/passwd"), "not_found"),
        (old_window, None, NO_SOURCE),
        (stray_window, None, NO_SOURCE),
    ] {
        let e = source(&inspector, json!({"window": window, "file": file})).await.unwrap_err();
        assert_eq!(e.code(), code, "{e}");
    }
    let e = source(&inspector, json!({"window": old_window})).await.unwrap_err();
    assert!(e.to_string().contains("one JavaScript bundle"), "{e}");

    // The others are refused still, and with the grant gone so is the Inspector.
    let e = source(&stray, json!({"window": notes_window})).await.unwrap_err();
    assert_eq!(e.code(), "permission_denied", "{e}");
    tool.request("perm", "revoke", json!({"app": INSPECTOR})).await.unwrap();
    let mut refused = false;
    for _ in 0..100 {
        refused = source(&inspector, json!({"window": notes_window}))
            .await
            .is_err_and(|e| e.code() == "permission_denied");
        if refused {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(refused, "revoked");
}

#[tokio::test]
async fn installing_keeps_the_sheet_an_app_came_with() {
    let dir = Dir(std::env::temp_dir().join(format!("ah-style-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let test_bus = TestBus::start(&dir.0.join("bus.sock"), Box::new(busd::policy::Grants::new())).await;
    let db = test_bus.system().await;
    db.claim("db").await.unwrap();
    let db_path = dir.0.join("db.sqlite");
    tokio::spawn(dbd::serve(db, db::Store::open(&db_path).unwrap(), dbd::Config::beside(&db_path)));
    let tool = test_bus.system().await;
    let sheet = "button { color: red }\n";
    let with = json!({"entry": MAIN, "files": {MAIN: "hello();\n", "apps/notes/src/style.css": sheet}});
    let without = json!({"entry": MAIN, "files": {MAIN: "hello();\n"}});
    for (sources, style) in [(&with, Some(sheet)), (&without, None)] {
        install(&tool, &dir.0, NOTES, "sources.json", &sources.to_string()).await;
        let found = tool.request("db", "query", json!({"type": "App"})).await.unwrap();
        assert_eq!(found["docs"][0]["data"]["style"].as_str(), style, "{found}");
    }
}
