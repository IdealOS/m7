//! remoted on a real broker, with dbd and secretsd, against an SSH server in
//! this process: adding a server, listing and opening files, writing edits
//! back, conflicts, and a server that goes away and comes back.

mod sshd;

use std::path::Path;
use std::time::{Duration, Instant};

use bus_client::{CallError, Client, Incoming};
use busd::testing::TestBus;
use protocol::db::Doc;
use protocol::perm::{self, Access, Grant, GrantsResult, Rule};
use protocol::remote::{
    RemoteListResult, RemoteOpenResult, RemoteProbeResult, RemoteServer, RemoteState, RemoteStatus, SERVICE,
};
use russh::keys::PublicKey;
use serde_json::{Value, json};

const APP: &str = "org.moxon-os.editor";

async fn call(c: &Client, method: &str, params: Value) -> Value {
    match c.request(SERVICE, method, params.clone()).await {
        Ok(v) => v,
        Err(e) => panic!("{method} {params}: {e}"),
    }
}

async fn refused(c: &Client, method: &str, params: Value) -> String {
    match c.request(SERVICE, method, params).await {
        Ok(v) => panic!("{method} worked: {v}"),
        Err(CallError::Bus(e)) => e.code,
        Err(e) => panic!("{method}: {e}"),
    }
}

async fn doc(tool: &Client, id: &str) -> Doc {
    serde_json::from_value(tool.request(protocol::db::SERVICE, "get", json!({"id": id})).await.unwrap())
        .unwrap()
}

/// Wait up to 5 s for `check`.
async fn until<F, Fut>(what: &str, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let start = Instant::now();
    while !check().await {
        assert!(start.elapsed() < Duration::from_secs(5), "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

#[test]
fn remote_files_open_write_back_and_conflict() {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    tokio::task::LocalSet::new().block_on(&runtime, async {
        let dir = std::env::temp_dir().join(format!("remoted-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        std::fs::create_dir_all(home.join("src")).unwrap();
        std::fs::write(home.join("notes.md"), "hello\n").unwrap();
        std::fs::write(home.join("src/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(home.join("blob.bin"), [0xff, 0xfe, 0x00]).unwrap();
        let bus = TestBus::start(&dir.join("bus.sock"), Box::new(busd::AllowAll)).await;

        // A stand-in permd: the Editor may create TextDocuments (and so
        // owns the ones made for it).
        let perm = bus.system().await;
        perm.claim(perm::SERVICE).await.unwrap();
        let grants = GrantsResult {
            version: 1,
            grants: vec![Grant {
                id: 1,
                app: APP.into(),
                rule: Rule::Data(perm::DataRule {
                    doc_type: "TextDocument".into(),
                    access: vec![Access::Create],
                    filter: Default::default(),
                }),
                granted: 0,
                by: "test".into(),
            }],
        };
        let mut perm_requests = perm.take_requests().unwrap();
        tokio::spawn(async move {
            while let Some(Incoming::Request { id, .. }) = perm_requests.next().await {
                let _ = perm.respond(id, Ok(serde_json::to_value(&grants).unwrap())).await;
            }
        });

        let db_bus = bus.system().await;
        db_bus.claim(protocol::db::SERVICE).await.unwrap();
        let db_path = dir.join("test.db");
        tokio::task::spawn_local(dbd::serve(
            db_bus,
            db::Store::open(&db_path).unwrap(),
            dbd::Config::beside(&db_path),
        ));
        let secrets = bus.system().await;
        secrets.claim(protocol::secrets::SERVICE).await.unwrap();
        tokio::spawn(secretsd::serve(secrets, secretsd::Store::open_in_memory(&[9; 32]).unwrap()));
        let remote = bus.system().await;
        remote.claim(SERVICE).await.unwrap();
        let config = remoted::Config {
            write_after: Duration::from_millis(100),
            retry: Duration::from_millis(300),
            // Sandboxed where the sandbox is real (Linux), so this shows SSH
            // works inside it; elsewhere sandboxes are only resource limits.
            helper: remoted::Helper::new(env!("CARGO_BIN_EXE_remote-helper"), cfg!(target_os = "linux")),
        };
        tokio::task::spawn_local(remoted::serve(remote, remoted::Servers::in_memory(), config));

        let tool = bus.system().await;
        let editor = bus.app(APP).await;

        // The device's key, made once and kept.
        let key = call(&editor, "key", json!({})).await["public_key"].as_str().unwrap().to_owned();
        assert!(key.starts_with("ssh-ed25519 "), "{key}");
        assert_eq!(call(&editor, "key", json!({})).await["public_key"], key);
        let mut sshd = sshd::Sshd::start(&home, "josh", PublicKey::from_openssh(&key).unwrap()).await;
        let port = sshd.port;

        // Probe shows the host key, and adding keeps it.
        let probe: RemoteProbeResult =
            serde_json::from_value(call(&editor, "probe", json!({"host": "127.0.0.1", "port": port})).await).unwrap();
        let host_key = sshd.host_key.public_key().clone();
        assert_eq!(probe.fingerprint, host_key.fingerprint(russh::keys::HashAlg::Sha256).to_string());
        let server: RemoteServer = serde_json::from_value(
            call(
                &editor,
                "add",
                json!({"name": "Box", "host": "127.0.0.1", "port": port, "user": "josh", "host_key": probe.host_key}),
            )
            .await,
        )
        .unwrap();
        assert_eq!(call(&editor, "servers", json!({})).await["servers"][0]["name"], "Box");

        // The home folder, folders first.
        let list: RemoteListResult =
            serde_json::from_value(call(&editor, "list", json!({"server": server.id})).await).unwrap();
        assert_eq!(list.path, std::fs::canonicalize(&home).unwrap().to_string_lossy());
        let names: Vec<_> = list.entries.iter().map(|e| (e.name.as_str(), e.dir)).collect();
        assert_eq!(names, [("src", true), ("blob.bin", false), ("notes.md", false)]);

        // Opening makes a document the app owns; opening again finds it.
        let open = json!({"server": server.id, "path": "notes.md"});
        let opened: RemoteOpenResult = serde_json::from_value(call(&editor, "open", open.clone()).await).unwrap();
        let d = doc(&tool, &opened.doc).await;
        assert_eq!(d.data["body"], "hello\n");
        assert_eq!(d.data["format"], "markdown");
        assert_eq!(d.data["title"], "notes.md");
        assert!(d.data["remote"]["path"].as_str().unwrap().ends_with("/home/notes.md"));
        let again: RemoteOpenResult = serde_json::from_value(call(&editor, "open", open.clone()).await).unwrap();
        assert_eq!(again.doc, opened.doc);
        let id = opened.doc.clone();

        // Status says where writing stands.
        let mut status = editor.request_stream(SERVICE, "status", json!({"doc": id})).await.unwrap();
        let mut states = Vec::new();
        let first: RemoteStatus =
            serde_json::from_value(tokio::time::timeout(Duration::from_secs(5), status.next()).await.unwrap().unwrap().unwrap())
                .unwrap();
        states.push(first.state);

        // An edit is written back a moment later.
        let edit = |body: &'static str| {
            let editor = editor.clone();
            let id = id.clone();
            async move {
                editor
                    .request(protocol::db::SERVICE, "update", json!({"id": id, "patch": {"body": body}}))
                    .await
                    .unwrap();
            }
        };
        edit("hello world\n").await;
        let notes = home.join("notes.md");
        until("the edit on the server", || async { read(&notes) == "hello world\n" }).await;
        until("the document's hash", || async {
            doc(&tool, &id).await.data["remote"]["hash"] == protocol::sha256::hex(b"hello world\n")
        })
        .await;
        while let Ok(Some(Ok(part))) = tokio::time::timeout(Duration::from_millis(300), status.next()).await {
            states.push(serde_json::from_value::<RemoteStatus>(part).unwrap().state);
        }
        assert_eq!(states.first(), Some(&RemoteState::Saved));
        assert!(states.contains(&RemoteState::Saving), "{states:?}");
        assert_eq!(states.last(), Some(&RemoteState::Saved), "{states:?}");

        // Someone changes the file on the server, and we edit too: a conflict,
        // and their file is left alone.
        std::fs::write(&notes, "theirs\n").unwrap();
        edit("mine\n").await;
        until("the conflict", || async { doc(&tool, &id).await.data["remote"]["conflict"].is_string() }).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(read(&notes), "theirs\n");
        assert_eq!(call(&editor, "theirs", json!({"doc": id})).await["text"], "theirs\n");

        // Keeping mine writes it over theirs.
        call(&editor, "resolve", json!({"doc": id, "keep": "mine"})).await;
        until("mine on the server", || async { read(&notes) == "mine\n" }).await;
        assert!(doc(&tool, &id).await.data["remote"].get("conflict").is_none());

        // Keeping theirs takes the server's file.
        std::fs::write(&notes, "theirs again\n").unwrap();
        edit("mine again\n").await;
        until("the second conflict", || async { doc(&tool, &id).await.data["remote"]["conflict"].is_string() })
            .await;
        call(&editor, "resolve", json!({"doc": id, "keep": "theirs"})).await;
        assert_eq!(doc(&tool, &id).await.data["body"], "theirs again\n");
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(read(&notes), "theirs again\n");

        // Reopening a file that changed on the server, with no edits here,
        // brings the document up to date.
        std::fs::write(&notes, "newer\n").unwrap();
        call(&editor, "open", open.clone()).await;
        assert_eq!(doc(&tool, &id).await.data["body"], "newer\n");

        // The server goes away: the edit waits, and goes out when it's back.
        sshd.stop();
        edit("written offline\n").await;
        let mut offline = editor.request_stream(SERVICE, "status", json!({"doc": id})).await.unwrap();
        let start = Instant::now();
        loop {
            let part = tokio::time::timeout(Duration::from_secs(5), offline.next()).await.unwrap().unwrap().unwrap();
            let s: RemoteStatus = serde_json::from_value(part).unwrap();
            if s.state == RemoteState::Offline {
                assert!(s.error.is_some());
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "never offline");
        }
        assert_eq!(read(&notes), "newer\n");
        sshd.restart().await;
        until("the offline edit on the server", || async { read(&notes) == "written offline\n" }).await;

        // What can't be opened.
        assert_eq!(refused(&editor, "open", json!({"server": server.id, "path": "blob.bin"})).await, "not_text");
        assert_eq!(refused(&editor, "open", json!({"server": server.id, "path": "nope.txt"})).await, "no_such_file");
        // Over the 10 MB cap: the helper reads no more than one byte past it.
        let big = protocol::remote::MAX_FILE_BYTES as usize + 1;
        std::fs::write(home.join("big.txt"), vec![b'a'; big]).unwrap();
        assert_eq!(refused(&editor, "open", json!({"server": server.id, "path": "big.txt"})).await, "too_big");
        assert_eq!(refused(&editor, "open", json!({"server": "nope", "path": "a"})).await, "no_such_server");
        let other = bus.app("org.example.other").await;
        assert_eq!(refused(&other, "theirs", json!({"doc": id})).await, "permission_denied");

        // A user the server won't let in, and a host key that changed.
        let root: RemoteServer = serde_json::from_value(
            call(&tool, "add", json!({"host": "127.0.0.1", "port": port, "user": "root", "host_key": probe.host_key}))
                .await,
        )
        .unwrap();
        assert_eq!(refused(&tool, "list", json!({"server": root.id})).await, "auth_failed");
        let wrong = {
            use russh::keys::PrivateKey;
            use russh::keys::ssh_key::private::Ed25519Keypair;
            PrivateKey::from(Ed25519Keypair::from_seed(&[1; 32])).public_key().to_openssh().unwrap()
        };
        let spoofed: RemoteServer = serde_json::from_value(
            call(&tool, "add", json!({"host": "localhost", "port": port, "user": "josh", "host_key": wrong})).await,
        )
        .unwrap();
        assert_eq!(refused(&tool, "list", json!({"server": spoofed.id})).await, "host_key_changed");

        call(&editor, "remove", json!({"server": root.id})).await;
        assert_eq!(call(&editor, "servers", json!({})).await["servers"].as_array().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    });
}

/// Add the test server at `port` as josh, checking its host key.
async fn add_server(editor: &Client, port: u16) -> RemoteServer {
    let probe: RemoteProbeResult =
        serde_json::from_value(call(editor, "probe", json!({"host": "127.0.0.1", "port": port})).await)
            .unwrap();
    serde_json::from_value(
        call(
            editor,
            "add",
            json!({"host": "127.0.0.1", "port": port, "user": "josh", "host_key": probe.host_key}),
        )
        .await,
    )
    .unwrap()
}

async fn refused_with(c: &Client, method: &str, params: Value) -> (String, String) {
    match c.request(SERVICE, method, params).await {
        Ok(v) => panic!("{method} worked: {v}"),
        Err(CallError::Bus(e)) => (e.code, e.message),
        Err(e) => panic!("{method}: {e}"),
    }
}

fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn a_password_signs_in_once_and_adds_the_device_key() {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    tokio::task::LocalSet::new().block_on(&runtime, async {
        let dir = std::env::temp_dir().join(format!("remoted-password-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bus = TestBus::start(&dir.join("bus.sock"), Box::new(busd::AllowAll)).await;
        let secrets = bus.system().await;
        secrets.claim(protocol::secrets::SERVICE).await.unwrap();
        tokio::spawn(secretsd::serve(secrets, secretsd::Store::open_in_memory(&[9; 32]).unwrap()));
        let remote = bus.system().await;
        remote.claim(SERVICE).await.unwrap();
        let config = remoted::Config {
            write_after: Duration::from_millis(100),
            retry: Duration::from_millis(300),
            helper: remoted::Helper::new(env!("CARGO_BIN_EXE_remote-helper"), cfg!(target_os = "linux")),
        };
        tokio::task::spawn_local(remoted::serve(remote, remoted::Servers::in_memory(), config));
        let editor = bus.app(APP).await;
        let key = call(&editor, "key", json!({})).await["public_key"].as_str().unwrap().to_owned();
        let key_part = key.split_whitespace().take(2).collect::<Vec<_>>().join(" ");

        // A server that takes a password, and has no ~/.ssh yet.
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let password = sshd::Password { password: "hunter2".into(), keyboard_only: false };
        let mut sshd = sshd::Sshd::start_with(&home, "josh", None, Some(password)).await;
        let server = add_server(&editor, sshd.port).await;

        // The device's key isn't taken yet, and the error says so.
        let (code, message) = refused_with(&editor, "list", json!({"server": server.id})).await;
        assert_eq!(code, "auth_failed");
        assert!(message.contains("doesn't accept this device's key"), "{message}");

        // A wrong password is refused, and says it was the password.
        let wrong = json!({"server": server.id, "password": "nope", "add_key": true});
        let (code, message) = refused_with(&editor, "sign_in", wrong).await;
        assert_eq!(code, "auth_failed");
        assert!(message.contains("didn't accept that password"), "{message}");
        assert!(!home.join(".ssh").exists());

        // The right one signs in and adds the key, as ssh-copy-id would.
        let right = json!({"server": server.id, "password": "hunter2", "add_key": true});
        assert_eq!(call(&editor, "sign_in", right.clone()).await["key_added"], true);
        let authorized = home.join(".ssh/authorized_keys");
        assert_eq!(mode(&home.join(".ssh")), 0o700);
        assert_eq!(mode(&authorized), 0o600);
        assert_eq!(read(&authorized).matches(&key_part).count(), 1, "{}", read(&authorized));
        // The signed-in connection is used.
        call(&editor, "list", json!({"server": server.id})).await;

        // A new connection logs in with the key alone.
        sshd.stop();
        // Let the stopped listener go before taking its port again.
        tokio::time::sleep(Duration::from_millis(50)).await;
        sshd.restart().await;
        let listed: RemoteListResult =
            serde_json::from_value(call(&editor, "list", json!({"server": server.id})).await).unwrap();
        assert_eq!(listed.path, std::fs::canonicalize(&home).unwrap().to_string_lossy());

        // Signing in again doesn't add the key twice.
        assert_eq!(call(&editor, "sign_in", right).await["key_added"], false);
        assert_eq!(read(&authorized).matches(&key_part).count(), 1);

        // A server that takes passwords only by keyboard-interactive login, with
        // an authorized_keys of its own (no newline at its end): the key goes
        // on a line of its own after it, and the file keeps its mode.
        let home2 = dir.join("home2");
        std::fs::create_dir_all(home2.join(".ssh")).unwrap();
        let other = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJ9zPVy4ANZAHn11tK1QCuxvqgKHwqPROaLeCJ1nNCxq laptop";
        let authorized2 = home2.join(".ssh/authorized_keys");
        std::fs::write(&authorized2, other).unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&authorized2, std::fs::Permissions::from_mode(0o640)).unwrap();
        }
        let password = sshd::Password { password: "s3cret".into(), keyboard_only: true };
        let sshd2 = sshd::Sshd::start_with(&home2, "josh", None, Some(password)).await;
        let server2 = add_server(&editor, sshd2.port).await;
        let sign_in = json!({"server": server2.id, "password": "s3cret", "add_key": true});
        assert_eq!(call(&editor, "sign_in", sign_in).await["key_added"], true);
        let text = read(&authorized2);
        assert!(text.starts_with(&format!("{other}\n{key_part}")), "{text}");
        assert!(text.ends_with('\n'));
        assert_eq!(mode(&authorized2), 0o640);

        // Without add_key it only signs in.
        let home3 = dir.join("home3");
        std::fs::create_dir_all(&home3).unwrap();
        let password = sshd::Password { password: "pw".into(), keyboard_only: false };
        let sshd3 = sshd::Sshd::start_with(&home3, "josh", None, Some(password)).await;
        let server3 = add_server(&editor, sshd3.port).await;
        let sign_in = json!({"server": server3.id, "password": "pw", "add_key": false});
        assert_eq!(call(&editor, "sign_in", sign_in).await["key_added"], false);
        assert!(!home3.join(".ssh").exists());
        call(&editor, "list", json!({"server": server3.id})).await;

        drop((sshd2, sshd3));
        let _ = std::fs::remove_dir_all(&dir);
    });
}
