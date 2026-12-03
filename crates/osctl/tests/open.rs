//! session's `open` with real processes: session starts busd, permd and dbd, and
//! two stand-in apps. `osctl app open` shows a Document in the app whose `App`
//! document says it opens them, which hears of it on its `opens` stream and is
//! granted read access to that document alone; an app that can't read a
//! document can't open it.
//!
//! Needs session, busd, permd and dbd next to osctl's binary, which `cargo test
//! --workspace` (and `make test`) builds.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn sibling(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_BIN_EXE_osctl")).with_file_name(name);
    assert!(
        path.exists(),
        "{} is missing; run `cargo build --workspace` (or `make test`) first",
        path.display()
    );
    path
}

fn osctl(socket: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_osctl"))
        .arg("--socket")
        .arg(socket)
        .args(args)
        .env_remove("IDEALOS_BUS_FD")
        .output()
        .unwrap();
    (
        out.status.success(),
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
    )
}

/// Run osctl until it succeeds (the services are starting), and return what it said.
fn osctl_ok(socket: &Path, args: &[&str]) -> String {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let (ok, out) = osctl(socket, args);
        if ok {
            return out;
        }
        assert!(Instant::now() < deadline, "osctl {args:?} kept failing: {out}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Wait until the file at `path` says something, and return it.
fn wait_text(path: &Path) -> String {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        if !text.trim().is_empty() {
            return text;
        }
        assert!(Instant::now() < deadline, "nothing in {}", path.display());
        std::thread::sleep(Duration::from_millis(50));
    }
}

struct Session {
    child: Child,
    dir: PathBuf,
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: plain kill(2) on the child we spawned.
        unsafe { libc::kill(self.child.id() as i32, libc::SIGTERM) };
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn open_shows_a_document_in_the_app_for_its_type_and_grants_it_that_one() {
    // Short: Unix socket paths are limited to about 100 bytes on macOS.
    let dir = std::env::temp_dir().join(format!("open-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("data")).unwrap();
    let socket = dir.join("bus.sock");
    let bin = env!("CARGO_BIN_EXE_osctl");
    let d = dir.display();

    // A handed connection belongs to one process, so each app waits for its
    // grants (the go file) before its one osctl. The reader listens for
    // documents; files tries to open the one named in its go file.
    let reader = dir.join("reader.sh");
    std::fs::write(
        &reader,
        format!("until [ -f {d}/go ]; do sleep 0.05; done\nexec {bin} bus stream session opens >> {d}/reader.out 2>&1\n"),
    )
    .unwrap();
    let files = dir.join("files.sh");
    std::fs::write(
        &files,
        format!(
            "until [ -f {d}/go ]; do sleep 0.05; done\n\
             {bin} bus call session open \"{{\\\"doc\\\": \\\"$(cat {d}/go)\\\"}}\" >> {d}/files.out 2>&1\n\
             exec sleep 1000\n"
        ),
    )
    .unwrap();
    let conf = dir.join("session.conf");
    std::fs::write(
        &conf,
        format!(
            "bus     always  bus=broker                  {busd} --socket {socket}\n\
             perm    always  bus=system                  {permd}\n\
             db      always  bus=system                  {dbd}\n\
             reader  always  bus=app:org.example.reader  /bin/sh {reader}\n\
             files   always  bus=app:org.example.files   /bin/sh {files}\n",
            busd = sibling("busd").display(),
            permd = sibling("permd").display(),
            dbd = sibling("dbd").display(),
            socket = socket.display(),
            reader = reader.display(),
            files = files.display(),
        ),
    )
    .unwrap();
    let log = std::fs::File::create(dir.join("session.log")).unwrap();
    // The "apps" are shell scripts writing beside them, which their sandboxes
    // (on Linux) would rightly refuse; this test is about what session does.
    let child = Command::new(sibling("session"))
        .arg(&conf)
        .env("IDEALOS_NO_SANDBOX", "1")
        .env("XDG_DATA_HOME", dir.join("data"))
        .stderr(log)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let session = Session { child, dir: dir.clone() };

    // The reader is installed as opening Documents; a Document to open.
    let app = r#"{"id": "org.example.reader", "name": "Reader", "opens": ["Document"]}"#;
    osctl_ok(&socket, &["db", "create", "App", app]);
    std::fs::write(dir.join("doc.pdf"), b"%PDF-1.4 not really").unwrap();
    let blob: serde_json::Value =
        serde_json::from_str(&osctl_ok(&socket, &["db", "put-blob", dir.join("doc.pdf").to_str().unwrap()]))
            .unwrap();
    let data = format!(
        r#"{{"blob": {{"$blob": "{}"}}, "type": "application/pdf"}}"#,
        blob["hash"].as_str().unwrap()
    );
    let doc: serde_json::Value =
        serde_json::from_str(&osctl_ok(&socket, &["db", "create", "Document", &data])).unwrap();
    let doc = doc["id"].as_str().unwrap().to_owned();
    // Both apps may reach session; neither may read Documents.
    for app in ["org.example.reader", "org.example.files"] {
        osctl_ok(&socket, &["perm", "grant", app, r#"{"capability": "service:session"}"#]);
    }
    // The broker follows permd's table as it's published: give it a moment.
    std::thread::sleep(Duration::from_millis(500));
    std::fs::write(dir.join("go"), &doc).unwrap();

    // files can't read the document, so it can't open it, and nothing is granted.
    let refused = wait_text(&dir.join("files.out"));
    assert!(refused.contains("not_found") || refused.contains("permission_denied"), "{refused}");

    // A tool opens it: in the reader, which hears of it and may now read it.
    let (ok, out) = osctl(&socket, &["app", "open", &doc]);
    assert!(ok, "{out}");
    assert_eq!(out.trim(), "opened in org.example.reader");
    let heard: serde_json::Value =
        serde_json::from_str(wait_text(&dir.join("reader.out")).lines().next().unwrap()).unwrap();
    assert_eq!(heard, serde_json::json!({"doc": doc, "type": "Document"}));
    let grants = osctl_ok(&socket, &["perm", "list", "org.example.reader"]);
    assert!(grants.contains(r#""$id""#) && grants.contains(&doc), "{grants}");
    let files_grants = osctl_ok(&socket, &["perm", "list", "org.example.files"]);
    assert!(!files_grants.contains("Document"), "{files_grants}");

    // A type no app opens.
    let note: serde_json::Value =
        serde_json::from_str(&osctl_ok(&socket, &["db", "create", "Setting", r#"{"key": "k"}"#])).unwrap();
    let (ok, out) = osctl(&socket, &["app", "open", note["id"].as_str().unwrap()]);
    assert!(!ok && out.contains("no app opens Setting documents"), "{out}");
    drop(session);
}
