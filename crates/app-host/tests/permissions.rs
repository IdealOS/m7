//! Apps against the real permission stack: the broker's grants policy, permd and
//! dbd, with the app on an app connection as session makes them. An app starts
//! with nothing, asks, the user answers in the (stand-in) compositor's prompt,
//! and revoking takes effect at once.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use app_host::runtime::{self, Exit, Program};
use bus_client::{Client, Incoming};
use busd::testing::TestBus;
use serde_json::{Value, json};

struct Stack {
    dir: PathBuf,
    bus: TestBus,
    /// The answer the stand-in compositor gives prompts, and how many it got.
    allow: Arc<Mutex<bool>>,
    prompts: Arc<Mutex<u32>>,
}

impl Stack {
    async fn start(name: &str) -> Stack {
        let dir = std::env::temp_dir().join(format!("ah-perm-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bus = TestBus::start(&dir.join("bus.sock"), Box::new(busd::policy::Grants::new())).await;
        let perm = bus.system().await;
        perm.claim("perm").await.unwrap();
        tokio::spawn(permd::serve(perm, permd::Store::open(&dir.join("grants.db")).unwrap()));
        let db = bus.system().await;
        db.claim("db").await.unwrap();
        let db_path = dir.join("db.sqlite");
        tokio::spawn(dbd::serve(db, db::Store::open(&db_path).unwrap(), dbd::Config::beside(&db_path)));
        let (allow, prompts) = (Arc::new(Mutex::new(true)), Arc::new(Mutex::new(0)));
        let compositor = bus.system().await;
        compositor.claim("compositor").await.unwrap();
        let mut requests = compositor.take_requests().unwrap();
        let (answer, count) = (allow.clone(), prompts.clone());
        tokio::spawn(async move {
            while let Some(Incoming::Request { id, method, .. }) = requests.next().await {
                assert_eq!(method, "prompt");
                *count.lock().unwrap() += 1;
                let allow = *answer.lock().unwrap();
                let _ = compositor.respond(id, Ok(json!({"allow": allow}))).await;
            }
        });
        let tool = bus.system().await;
        tool.request("db", "schemas", Value::Null).await.unwrap();
        tool.request("perm", "grants", json!({})).await.unwrap();
        Stack { dir, bus, allow, prompts }
    }

    /// Run `source` as app `id` and return what it passed to `__moxon.exit`.
    async fn run(&self, id: &str, source: &str) -> i32 {
        self.run_program(id, Program::Bundle { name: "test.js".into(), source: source.into() }).await
    }

    async fn run_program(&self, id: &str, program: Program) -> i32 {
        let client = self.bus.app(id).await;
        let local = tokio::task::LocalSet::new();
        let exit = tokio::time::timeout(
            Duration::from_secs(30),
            local.run_until(runtime::run_program(client, program, Some(id))),
        )
        .await
        .expect("finished in time")
        .unwrap();
        match exit {
            Exit::Code(c) => c,
            other => panic!("{other:?}"),
        }
    }

    async fn tool(&self) -> Client {
        self.bus.system().await
    }
}

impl Drop for Stack {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// JS that tries to create a Note: exits 0 if it could, 1 if refused with
/// permission_denied, 2 otherwise.
const CREATE: &str = r#"
__moxon.request("db", "create", {type: "Note", data: {title: "x"}}).then(
  () => __moxon.exit(0),
  (e) => __moxon.exit(e.code === "permission_denied" ? 1 : 2));
"#;

#[tokio::test]
async fn an_app_without_grants_is_refused_and_a_prompt_grants_access() {
    let s = Stack::start("prompt").await;
    assert_eq!(s.run("org.example.notes", CREATE).await, 1, "no grant: permission_denied");

    // The user turns it down, then allows it.
    let ask = r#"
      __moxon.request("perm", "request", {rules: [{type: "Note", access: ["create"]}], reason: "to save notes"}, {timeoutMs: 600000})
        .then((r) => __moxon.exit(r.granted ? 0 : 1), () => __moxon.exit(2));
    "#;
    *s.allow.lock().unwrap() = false;
    assert_eq!(s.run("org.example.notes", ask).await, 1);
    assert_eq!(s.run("org.example.notes", CREATE).await, 1);
    *s.allow.lock().unwrap() = true;
    assert_eq!(s.run("org.example.notes", ask).await, 0);
    assert_eq!(*s.prompts.lock().unwrap(), 2);
    // The broker and dbd follow permd's publish; give it a moment.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(s.run("org.example.notes", CREATE).await, 0, "granted");
    assert_eq!(s.run("org.example.other", CREATE).await, 1, "only for that app");
}

#[tokio::test]
async fn revoking_database_access_takes_effect_immediately() {
    let s = Stack::start("revoke").await;
    let tool = s.tool().await;
    tool.request(
        "perm",
        "grant",
        json!({"app": "org.example.notes", "rules": [{"type": "Note", "access": ["read", "create"]}]}),
    )
    .await
    .unwrap();
    tool.request("db", "create", json!({"type": "Note", "data": {"title": "theirs"}})).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let count = r#"__moxon.request("db", "query", {type: "Note"}).then((r) => __moxon.exit(r.docs.length), () => __moxon.exit(99));"#;
    assert_eq!(s.run("org.example.notes", count).await, 1);
    assert_eq!(s.run("org.example.notes", CREATE).await, 0);
    assert_eq!(s.run("org.example.notes", count).await, 2);

    tool.request("perm", "revoke", json!({"app": "org.example.notes"})).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(s.run("org.example.notes", count).await, 1, "only the one it made");
    assert_eq!(s.run("org.example.notes", CREATE).await, 1, "and it can't make more");
}

#[tokio::test]
async fn service_grants_open_other_services_to_an_app() {
    let s = Stack::start("service").await;
    let svc = s.tool().await;
    svc.claim("weather").await.unwrap();
    let mut requests = svc.take_requests().unwrap();
    tokio::spawn(async move {
        while let Some(Incoming::Request { id, .. }) = requests.next().await {
            let _ = svc.respond(id, Ok(json!("sunny"))).await;
        }
    });
    let ask = r#"__moxon.request("weather", "now", null).then(() => __moxon.exit(0), (e) => __moxon.exit(e.code === "permission_denied" ? 1 : 2));"#;
    assert_eq!(s.run("org.example.app", ask).await, 1);
    s.tool()
        .await
        .request(
            "perm",
            "grant",
            json!({"app": "org.example.app", "rules": [{"capability": "service:weather"}]}),
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(s.run("org.example.app", ask).await, 0);
}

#[tokio::test]
async fn an_installed_apps_assets_are_blobs_it_and_only_it_may_read() {
    let s = Stack::start("assets").await;
    let app_dir = s.dir.join("cards");
    std::fs::create_dir_all(app_dir.join("assets")).unwrap();
    std::fs::write(app_dir.join("app.js"), "__moxon.exit(0);").unwrap();
    std::fs::write(app_dir.join("assets").join("back.png"), b"a card's back").unwrap();
    std::fs::write(app_dir.join("assets").join("AS.png"), b"the ace of spades").unwrap();
    let manifest = app_host::install::Manifest {
        id: "org.example.cards".into(),
        name: "Cards".into(),
        version: Some("1.0.0".into()),
        autostart: false,
        permissions: Vec::new(),
        opens: Vec::new(),
        schemes: Vec::new(),
        category: None,
        keymap: None,
        widgets: Vec::new(),
    };
    let tool = s.tool().await;
    let done = app_host::install::install(&tool, &manifest, &app_dir.join("app.js")).await.unwrap();
    let doc = tool.request("db", "get", json!({"id": done.doc})).await.unwrap();
    let assets = doc["data"]["assets"].as_object().expect("the App document lists its assets");
    let names: Vec<&String> = assets.keys().collect();
    assert_eq!(names, ["AS.png", "back.png"]);
    let back = assets["back.png"]["$blob"].as_str().unwrap().to_owned();

    // The app (as app-host runs it) may read its own assets' blobs; another may not.
    let info = |hash: &str| {
        format!(
            r#"__moxon.request("db", "blob_info", {{hash: "{hash}"}}).then(
              () => __moxon.exit(0),
              (e) => __moxon.exit(e.code === "permission_denied" ? 1 : 2));"#
        )
    };
    assert_eq!(s.run("org.example.cards", &info(&back)).await, 0);
    assert_eq!(s.run("org.example.other", &info(&back)).await, 1);

    // Installing the same files again changes nothing.
    let again = app_host::install::install(&tool, &manifest, &app_dir.join("app.js")).await.unwrap();
    assert!(!again.changed);
}

/// Installing an app and then uninstalling it leaves the database, the blobs and
/// the grants as they were, and the documents the app worked on where they are.
#[tokio::test]
async fn uninstalling_an_app_leaves_things_as_they_were_before_it_was_installed() {
    use app_host::install;
    let s = Stack::start("uninstall").await;
    let tool = s.tool().await;
    // What there is of everything an install touches.
    async fn census(tool: &Client) -> Value {
        let mut all = serde_json::Map::new();
        for kind in ["App", "StyleSheet", "Note"] {
            let docs = tool.request("db", "query", json!({"type": kind, "limit": 100})).await.unwrap();
            all.insert(kind.into(), docs["docs"].clone());
        }
        all.insert(
            "grants".into(),
            tool.request("perm", "grants", json!({})).await.unwrap()["grants"].clone(),
        );
        Value::Object(all)
    }
    // Someone's note, and another app, which must both be as they were after.
    tool.request("db", "create", json!({"type": "Note", "data": {"title": "mine"}})).await.unwrap();
    let other = install::Manifest {
        id: "org.example.other".into(),
        name: "Other".into(),
        version: Some("1.0.0".into()),
        autostart: false,
        permissions: vec![serde_json::from_value(json!({"type": "Note", "access": ["read"]})).unwrap()],
        opens: Vec::new(),
        schemes: Vec::new(),
        category: None,
        keymap: None,
        widgets: Vec::new(),
    };
    let other_dir = s.dir.join("other");
    std::fs::create_dir_all(&other_dir).unwrap();
    std::fs::write(other_dir.join("app.js"), "__moxon.exit(0); // other").unwrap();
    install::install(&tool, &other, &other_dir.join("app.js")).await.unwrap();
    install::grant(&tool, &other).await.unwrap();
    // An app that came with the system stays: the next start would bring it back.
    let builtin =
        install::Manifest { id: "org.example.builtin".into(), name: "Built In".into(), ..other.clone() };
    install::install_from_system(&tool, &builtin, &other_dir.join("app.js")).await.unwrap();
    // Installing it by hand, as a developer does, doesn't make it removable.
    assert!(!install::install(&tool, &builtin, &other_dir.join("app.js")).await.unwrap().changed);
    let refused = install::uninstall(&tool, "org.example.builtin", false).await.unwrap_err();
    assert!(matches!(&refused, bus_client::CallError::Bus(e) if e.code == install::SYSTEM_APP), "{refused}");
    assert!(refused.to_string().contains("Built In came with the system"), "{refused}");
    let before = census(&tool).await;

    // Install an app with code, an asset, grants, and an edit to its style sheet.
    let app_dir = s.dir.join("cards");
    std::fs::create_dir_all(app_dir.join("assets")).unwrap();
    std::fs::write(app_dir.join("app.js"), "__moxon.exit(0); // cards").unwrap();
    std::fs::write(app_dir.join("assets").join("back.png"), b"a card's back").unwrap();
    let cards = install::Manifest {
        id: "org.example.cards".into(),
        name: "Cards".into(),
        permissions: vec![
            serde_json::from_value(json!({"type": "Note", "access": ["read", "write", "create"]})).unwrap(),
            serde_json::from_value(json!({"capability": "network"})).unwrap(),
        ],
        ..other.clone()
    };
    let done = install::install(&tool, &cards, &app_dir.join("app.js")).await.unwrap();
    assert_eq!(install::grant(&tool, &cards).await.unwrap().len(), 2);
    let sheet = json!({"type": "StyleSheet", "data": {"target": "app:org.example.cards", "css": "button { gap: 4 }"}});
    tool.request("db", "create", sheet).await.unwrap();
    let doc = tool.request("db", "get", json!({"id": done.doc})).await.unwrap();
    let asset = doc["data"]["assets"]["back.png"]["$blob"].as_str().unwrap().to_owned();
    // While it is installed, the app writes a note: that is the person's, and stays.
    assert_eq!(s.run("org.example.cards", CREATE).await, 0);
    assert_ne!(census(&tool).await, before);

    // Asking what would go changes nothing.
    let would = install::uninstall(&tool, "org.example.cards", true).await.unwrap();
    assert_eq!(
        (would.name.as_str(), would.grants, would.style_edits, would.erased.docs),
        ("Cards", 2, true, 2)
    );
    assert_eq!(would.erased.blobs, 2, "its code and its asset");
    assert!(install::find(&tool, "org.example.cards").await.unwrap().is_some());

    install::stop(&tool, "org.example.cards").await.expect("no session here: as stopped as it needs to be");
    let gone = install::uninstall(&tool, "org.example.cards", false).await.unwrap();
    assert_eq!(gone, would, "what went is what it said would");

    // As before, but for the note the app wrote.
    let mut after = census(&tool).await;
    let notes = after["Note"].as_array_mut().unwrap();
    assert_eq!(notes.len(), 2, "the app's note stays");
    notes.retain(|n| n["data"]["title"] == "mine");
    assert_eq!(after, before);
    // Its code and asset are gone from the blob store.
    for hash in [done.hash.as_str(), asset.as_str()] {
        let info = tool.request("db", "blob_info", json!({"hash": hash})).await;
        assert!(info.is_err(), "{hash}: {info:?}");
    }
    // It may do nothing now, and uninstalling it again says it isn't installed.
    assert_eq!(s.run("org.example.cards", CREATE).await, 1);
    let again = install::uninstall(&tool, "org.example.cards", false).await.unwrap_err();
    assert!(again.to_string().contains("no app org.example.cards is installed"), "{again}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_app_stores_a_blob() {
    let stack = Stack::start("store-blob").await;
    let source = r#"
        const hash = await __moxon.storeBlob("aGVsbG8=");
        const bad = await __moxon.storeBlob("not base64!").catch((e) => e.code);
        const hello = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        __moxon.exit(hash === hello && bad === "bad_request" ? 0 : 1);
    "#;
    assert_eq!(stack.run("org.example.draw", source).await, 0);
    let hash = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
    let info = stack.tool().await.request("db", "blob_info", json!({"hash": hash})).await.unwrap();
    assert_eq!((info["size"].as_u64(), info["refs"].as_u64()), (Some(5), Some(0)));
}

/// The broker checks a WebAssembly app's calls against its grants, as any app's.
#[tokio::test]
async fn a_webassembly_app_gets_what_its_granted() {
    let s = Stack::start("wasm").await;
    let app = "org.example.grants";
    let rules = json!([{"type": "Note", "access": ["create"]}]);
    s.tool().await.request("perm", "grant", json!({"app": app, "rules": rules})).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let guest = Program::read(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/guest.wasm")));
    assert_eq!(s.run_program(app, guest.unwrap()).await, 0);
}

/// An app under its old id goes once the system has it under its new one, and nothing
/// else does.
#[tokio::test]
async fn a_renamed_system_app_is_there_once() {
    use app_host::install;
    let s = Stack::start("renamed").await;
    let tool = s.bus.system().await;
    let manifest = |id: &str| -> install::Manifest {
        serde_json::from_value(
            json!({"id": id, "name": id, "version": "1.0.0", "permissions": [{"capability": "network"}]}),
        )
        .unwrap()
    };
    let code = async |id: &str| {
        let dir = s.dir.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        let code = dir.join("app.js");
        std::fs::write(&code, format!("__moxon.exit(0); // {id}")).unwrap();
        code
    };
    let add = async |id: &str| {
        install::install_from_system(&tool, &manifest(id), &code(id).await).await.unwrap();
    };
    // As the system before the rename left them: no installer takes those ids now.
    let before = async |id: &str, system: bool| {
        let data = json!({"id": id, "name": id, "system": system});
        tool.request("db", "create", json!({"type": "App", "data": data})).await.unwrap();
        install::grant(&tool, &manifest(id)).await.unwrap();
    };
    before("org.idealos.mail", true).await;
    before("org.idealos.notes", true).await;
    before("org.idealos.passwords", false).await;
    add("org.moxon-os.passwords").await;
    assert!(install::remove_renamed(&tool).await.unwrap().is_empty(), "none is there under both");

    add("org.moxon-os.mail").await;
    assert_eq!(install::remove_renamed(&tool).await.unwrap(), ["org.idealos.mail"]);
    let left = install::installed(&tool).await.unwrap();
    let mut left: Vec<&str> = left.iter().map(|d| d.data["id"].as_str().unwrap()).collect();
    left.sort_unstable();
    assert_eq!(
        left,
        ["org.idealos.notes", "org.idealos.passwords", "org.moxon-os.mail", "org.moxon-os.passwords"]
    );
    let held = tool.request("perm", "grants", json!({"app": "org.idealos.mail"})).await.unwrap();
    assert_eq!(held["grants"].as_array().unwrap().len(), 1, "kept, for going back");
    assert!(install::remove_renamed(&tool).await.unwrap().is_empty());

    // What Passwords was allowed is still there under its old id: nobody gets it.
    let (was, is) = ("org.idealos.passwords", "org.moxon-os.passwords");
    let why = install::install(&tool, &manifest(was), &code(was).await).await.unwrap_err().to_string();
    assert!(why.contains(was) && why.contains(is), "{why}");
}
