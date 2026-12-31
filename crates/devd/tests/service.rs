//! devd on a real broker, with a pretend compositor and, in a scratch repository,
//! a stand-in `tools/ui-save.ts` that says what it was given: the app's folder
//! comes from the window's owner, the tree goes in, the report comes back. And
//! a stand-in `tools/ui-source.ts` that echoes the place it was given.

use busd::testing::TestBus;
use protocol::dev::{SourceFilesResult, SourceReadResult, UiSaveResult};
use serde_json::{Value, json};

/// Answers `inspect_windows` and `inspect_tree` as the compositor would.
async fn fake_compositor(bus: &TestBus) {
    let c = bus.system().await;
    c.claim("compositor").await.unwrap();
    let mut requests = c.take_requests().unwrap();
    tokio::spawn(async move {
        while let Some(bus_client::Incoming::Request { id, method, params, .. }) = requests.next().await {
            let answer = match method.as_str() {
                "inspect_windows" => Ok(json!({"windows": [
                    {"window": 3, "owner": "org.moxon-os.notes", "title": "Notes",
                     "rect": {"x": 0, "y": 0, "w": 100, "h": 100}, "workspace": 1, "active": true},
                    {"window": 4, "owner": "conn:9", "title": "By hand",
                     "rect": {"x": 0, "y": 0, "w": 100, "h": 100}, "workspace": 1, "active": false},
                    {"window": 5, "title": "Top bar",
                     "rect": {"x": 0, "y": 0, "w": 100, "h": 100}, "workspace": 1, "active": false},
                ]})),
                "inspect_tree" => Ok(
                    json!({"window": params["window"], "root": {"id": 1, "type": "group", "props": {}, "children": [
                        {"id": 2, "type": "label", "props": {"debug_src": "40:12", "text": "Hi"}},
                    ]}}),
                ),
                _ => Err(protocol::BusError { code: "bad_request".into(), message: method }),
            };
            let _ = c.respond(id, answer).await;
        }
    });
}

/// A scratch repository: apps/notes, and a ui-save that reports its arguments
/// and the tree's root type, or fails when told to.
fn scratch_repo(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("devd-svc-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("apps/notes")).unwrap();
    std::fs::create_dir_all(dir.join("tools")).unwrap();
    std::fs::write(dir.join("apps/notes/package.json"), r#"{"moxon": {"id": "org.moxon-os.notes"}}"#)
        .unwrap();
    std::fs::write(
        dir.join("tools/ui-save.ts"),
        r#"import { readFileSync } from "node:fs";
const args = process.argv.slice(2);
const tree = JSON.parse(readFileSync(0, "utf8"));
if (process.env.DEVD_TEST_FAIL) { console.error("ui-save: dist/app.js.map is missing"); process.exit(1); }
console.log(JSON.stringify({ dry_run: args.includes("--dry-run"), items: [
  { saved: true, what: args.join(" "), where: tree.root.type },
] }));
"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("tools/ui-source.ts"),
        r#"const [app, src] = process.argv.slice(2);
console.log(JSON.stringify({ file: "src/main.ts", line: 7, col: 3, text: `${app} ${src}`, stale: true }));
"#,
    )
    .unwrap();
    dir
}

async fn start(name: &str) -> (TestBus, std::path::PathBuf, bus_client::Client) {
    let repo = scratch_repo(name);
    let bus = TestBus::start(&repo.join("bus.sock"), Box::new(busd::AllowAll)).await;
    fake_compositor(&bus).await;
    let svc = bus.system().await;
    svc.claim("dev").await.unwrap();
    tokio::spawn(devd::serve(svc, devd::Dev { repo: repo.clone(), node: "node".into() }));
    let app = bus.app("org.moxon-os.inspector").await;
    (bus, repo, app)
}

#[tokio::test]
async fn the_windows_app_is_saved_with_its_tree() {
    let (_bus, repo, app) = start("save").await;
    let r: UiSaveResult =
        serde_json::from_value(app.request("dev", "ui_save", json!({"window": 3})).await.unwrap()).unwrap();
    assert_eq!(r.app, "apps/notes");
    assert!(!r.dry_run);
    assert_eq!(r.items.len(), 1);
    assert_eq!(r.items[0].what, "apps/notes --tree - --json", "the folder from the owner's id");
    assert_eq!(r.items[0].place.as_deref(), Some("group"), "the compositor's tree went in");

    let dry: UiSaveResult = serde_json::from_value(
        app.request("dev", "ui_save", json!({"window": 3, "dry_run": true})).await.unwrap(),
    )
    .unwrap();
    assert!(dry.dry_run);
    assert!(dry.items[0].what.ends_with("--dry-run"));
    let _ = std::fs::remove_dir_all(&repo);
}

#[tokio::test]
async fn windows_with_no_app_folder_are_refused() {
    let (_bus, repo, app) = start("refuse").await;
    for (window, says) in [(4, "no app"), (5, "service's"), (99, "no window 99")] {
        let e = app.request("dev", "ui_save", json!({"window": window})).await.unwrap_err();
        assert_eq!(e.code(), "not_found", "window {window}");
        assert!(e.to_string().contains(says), "window {window}: {e}");
    }
    let e = app.request("dev", "ui_save", json!({"window": "3"})).await.unwrap_err();
    assert_eq!(e.code(), "bad_request");
    let e = app.request("dev", "explode", Value::Null).await.unwrap_err();
    assert_eq!(e.code(), "bad_request");
    let _ = std::fs::remove_dir_all(&repo);
}

#[tokio::test]
async fn a_failing_ui_save_says_why() {
    let (_bus, repo, app) = start("fail").await;
    // The stand-in fails when told to, as ui-save does without a source map.
    let script = repo.join("tools/ui-save.ts");
    let text = std::fs::read_to_string(&script).unwrap().replace("process.env.DEVD_TEST_FAIL", "true");
    std::fs::write(&script, text).unwrap();
    let e = app.request("dev", "ui_save", json!({"window": 3})).await.unwrap_err();
    assert_eq!(e.code(), "failed");
    assert!(e.to_string().contains("dist/app.js.map is missing"), "{e}");
    assert!(!e.to_string().contains("ui-save: ui-save"), "{e}");
    let _ = std::fs::remove_dir_all(&repo);
}

#[tokio::test]
async fn a_nodes_source_is_read_from_its_place_in_the_bundle() {
    let (_bus, repo, app) = start("source").await;
    let r: SourceReadResult = serde_json::from_value(
        app.request("dev", "source_read", json!({"window": 3, "node": 2})).await.unwrap(),
    )
    .unwrap();
    assert_eq!(r.app, "apps/notes");
    assert_eq!((r.file.as_str(), r.line, r.col, r.stale), ("src/main.ts", 7, 3, true));
    assert_eq!(r.text, "apps/notes 40:12", "the folder from the owner's id, the place from the tree");
    for (node, says) in [(1, "SDK that says where"), (9, "no node 9")] {
        let e = app.request("dev", "source_read", json!({"window": 3, "node": node})).await.unwrap_err();
        assert_eq!(e.code(), "not_found", "node {node}");
        assert!(e.to_string().contains(says), "node {node}: {e}");
    }
    let _ = std::fs::remove_dir_all(&repo);
}

#[tokio::test]
async fn an_apps_source_files_are_listed_and_only_those_are_read() {
    let (_bus, repo, app) = start("files").await;
    let src = repo.join("apps/notes/src");
    std::fs::create_dir_all(src.join("games")).unwrap();
    for (name, text) in [
        ("main.ts", "one\n"),
        ("style.css", "a {}"),
        ("games/go.ts", "go"),
        (".secret.ts", "x"),
        ("notes.txt", "x"),
    ] {
        std::fs::write(src.join(name), text).unwrap();
    }
    std::fs::write(repo.join("outside.ts"), "x").unwrap();
    std::os::unix::fs::symlink(repo.join("outside.ts"), src.join("link.ts")).unwrap();
    let ask = async |params: Value| app.request("dev", "source_files", params).await;
    let list: SourceFilesResult = serde_json::from_value(ask(json!({"window": 3})).await.unwrap()).unwrap();
    assert_eq!((list.app.as_str(), &list.text), ("apps/notes", &None));
    assert_eq!(list.files, ["src/games/go.ts", "src/main.ts", "src/style.css"]);
    let one: SourceFilesResult =
        serde_json::from_value(ask(json!({"window": 3, "file": "src/main.ts"})).await.unwrap()).unwrap();
    assert_eq!(one.text.as_deref(), Some("one\n"), "as it is on disk now");
    for file in ["package.json", "../../outside.ts", "src/link.ts", "src/.secret.ts", "/etc/hosts", ""] {
        let e = ask(json!({"window": 3, "file": file})).await.unwrap_err();
        assert_eq!(e.code(), "not_found", "{file:?}");
    }
    assert_eq!(ask(json!({"window": 4})).await.unwrap_err().code(), "not_found", "an app run by hand");
    let _ = std::fs::remove_dir_all(&repo);
}
