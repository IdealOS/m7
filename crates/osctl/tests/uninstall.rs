//! `osctl app uninstall` with real processes: session starts busd, permd and dbd;
//! osctl installs an app, which session runs (a stand-in for app-host that only
//! waits), says what removing it would take away, and then removes it: the app
//! is stopped, and no longer listed.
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

/// What `osctl ARGS` printed, and whether it succeeded.
fn osctl(socket: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_osctl"))
        .arg("--socket")
        .arg(socket)
        .args(args)
        .env_remove("IDEALOS_BUS_FD")
        .output()
        .unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    (out.status.success(), text)
}

/// Run osctl until it succeeds and `ok` holds for what it prints, and return that.
fn osctl_until(socket: &Path, args: &[&str], ok: impl Fn(&str) -> bool) -> String {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let (success, text) = osctl(socket, args);
        if success && ok(&text) {
            return text;
        }
        assert!(Instant::now() < deadline, "osctl {args:?} never said what was wanted: {text}");
        std::thread::sleep(Duration::from_millis(100));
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

/// Start session with the bus, permd and dbd in a new folder `name`, running
/// `app_host` for each app, with an app as a build leaves it (a file it ships,
/// a permission) in the folder's `cards`.
fn start(name: &str, app_host: &str) -> (Session, PathBuf, PathBuf) {
    start_with(name, app_host, &[])
}

/// [`start`], with stand-in apps `askers` (a name and an app id each): once the
/// folder's `go` file is there, each asks session to uninstall the app in `cards`,
/// writing the answer to its `NAME.out`.
fn start_with(name: &str, app_host: &str, askers: &[(&str, &str)]) -> (Session, PathBuf, PathBuf) {
    // Short: Unix socket paths are limited to about 100 bytes on macOS.
    let dir = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("data")).unwrap();
    let socket = dir.join("bus.sock");

    // An app as a build leaves it, with a file it ships and a permission.
    let app = dir.join("cards");
    std::fs::create_dir_all(app.join("assets")).unwrap();
    std::fs::write(app.join("app.js"), "// cards").unwrap();
    std::fs::write(app.join("assets").join("back.png"), b"a card's back").unwrap();
    let manifest = r#"{"id": "org.example.cards", "name": "Cards", "version": "1.0.0",
        "permissions": [{"capability": "network"}]}"#;
    std::fs::write(app.join("manifest.json"), manifest).unwrap();
    let mut asking = String::new();
    for (name, id) in askers {
        let script = dir.join(format!("{name}.sh"));
        let (d, bin) = (dir.display(), env!("CARGO_BIN_EXE_osctl"));
        // A handed connection belongs to one process: one osctl each.
        let ask = format!(
            "until [ -f {d}/go ]; do sleep 0.05; done\n\
             {bin} bus call session uninstall '{{\"app\": \"org.example.cards\"}}' >> {d}/{name}.out 2>&1\n\
             echo done >> {d}/{name}.out\n\
             exec sleep 1000\n"
        );
        std::fs::write(&script, ask).unwrap();
        asking += &format!("{name}  always  bus=app:{id}  /bin/sh {}\n", script.display());
    }
    let conf = dir.join("session.conf");
    std::fs::write(
        &conf,
        format!(
            "bus   always  bus=broker  {busd} --socket {socket}\n\
             perm  always  bus=system  {permd}\n\
             db    always  bus=system  {dbd}\n{asking}",
            busd = sibling("busd").display(),
            permd = sibling("permd").display(),
            dbd = sibling("dbd").display(),
            socket = socket.display(),
        ),
    )
    .unwrap();
    let child = Command::new(sibling("session"))
        .arg(&conf)
        .env("IDEALOS_NO_SANDBOX", "1")
        .env("IDEALOS_APP_HOST", app_host)
        .env("XDG_DATA_HOME", dir.join("data"))
        .stderr(std::fs::File::create(dir.join("session.log")).unwrap())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    osctl_until(&socket, &["app", "list"], |_| true);
    (Session { child, dir }, socket, app)
}

#[test]
fn uninstall_says_what_would_go_then_stops_and_removes_the_app() {
    // What session runs for an app here: something that only waits.
    let host = std::env::temp_dir().join(format!("unin-host-{}.sh", std::process::id()));
    std::fs::write(&host, "exec sleep 1000\n").unwrap();
    let (_session, socket, app) = start("unin", &format!("/bin/sh {}", host.display()));
    let cards = "org.example.cards";
    let installed =
        osctl_until(&socket, &["app", "install", app.to_str().unwrap()], |t| t.contains("launched"));
    assert!(installed.contains("granted org.example.cards"), "{installed}");
    osctl_until(&socket, &["app", "list"], |t| t.contains(cards) && t.contains("running"));

    // Without --yes, it says what would go and changes nothing.
    let (ok, would) = osctl(&socket, &["app", "uninstall", cards]);
    assert!(ok, "{would}");
    assert!(would.starts_with("Would remove Cards (org.example.cards):"), "{would}");
    assert!(would.contains("2 files"), "its code and the file it came with: {would}");
    assert!(would.contains("the 1 permission it has"), "{would}");
    assert!(would.contains("The documents it worked on stay."), "{would}");
    assert!(would.contains("osctl app uninstall org.example.cards --yes yes"), "{would}");
    let (_, list) = osctl(&socket, &["app", "list"]);
    assert!(list.contains(cards) && list.contains("running"), "{list}");

    // With it, the app is stopped and gone, with its permissions.
    let (ok, gone) = osctl(&socket, &["app", "uninstall", cards, "--yes", "yes"]);
    assert!(ok, "{gone}");
    assert!(gone.starts_with("Removed Cards (org.example.cards):"), "{gone}");
    assert!(gone.contains("the 1 permission\n"), "{gone}");
    let (_, list) = osctl(&socket, &["app", "list"]);
    assert!(!list.contains(cards), "{list}");
    let (_, running) = osctl(&socket, &["bus", "call", "session", "apps", "null"]);
    assert!(!running.contains(cards), "{running}");
    let (_, grants) = osctl(&socket, &["bus", "call", "perm", "grants", "{}"]);
    assert!(!grants.contains(cards), "{grants}");

    // There is nothing to remove a second time.
    let (ok, again) = osctl(&socket, &["app", "uninstall", cards, "--yes", "yes"]);
    assert!(!ok && again.contains("no app org.example.cards is installed"), "{again}");
    let _ = std::fs::remove_file(&host);
}

/// Session's own `uninstall`, which Settings asks for: it runs the real app-host
/// to remove the app, and forgets about it.
#[test]
fn session_has_app_host_remove_an_app() {
    let (_session, socket, app) = start("unse", sibling("app-host").to_str().unwrap());
    let cards = "org.example.cards";
    osctl_until(&socket, &["app", "install", app.to_str().unwrap()], |t| t.contains("launched"));
    osctl_until(&socket, &["app", "list"], |t| t.contains(cards));
    let (ok, said) =
        osctl(&socket, &["bus", "call", "session", "uninstall", r#"{"app": "org.example.cards"}"#]);
    assert!(ok, "{said}");
    osctl_until(&socket, &["app", "list"], |t| !t.contains(cards));
    let (_, grants) = osctl(&socket, &["bus", "call", "perm", "grants", "{}"]);
    assert!(!grants.contains(cards), "{grants}");
    // Asked again, there is nothing to remove, which only the log says.
    let (ok, said) =
        osctl(&socket, &["bus", "call", "session", "uninstall", r#"{"app": "org.example.cards"}"#]);
    assert!(ok, "{said}");
}

/// What the Remove button does: Settings, an app, asks session. Another app that
/// may reach session is refused, and the app it asked about stays.
#[test]
fn settings_may_have_an_app_removed_and_no_other_app_may() {
    let askers = [("settings", "org.moxon-os.settings"), ("nosy", "org.example.nosy")];
    let (session, socket, app) = start_with("unap", sibling("app-host").to_str().unwrap(), &askers);
    let cards = "org.example.cards";
    osctl_until(&socket, &["app", "install", app.to_str().unwrap()], |t| t.contains("launched"));
    for (_, id) in askers {
        osctl_until(&socket, &["perm", "grant", id, r#"{"capability": "service:session"}"#], |_| true);
    }
    // session and the broker follow permd's table as it's published: a moment.
    std::thread::sleep(Duration::from_millis(500));
    std::fs::write(session.dir.join("go"), "").unwrap();
    let said = |name: &str| {
        let path = session.dir.join(format!("{name}.out"));
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            if text.contains("done") {
                return text;
            }
            assert!(Instant::now() < deadline, "{name} never finished: {text}");
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let nosy = said("nosy");
    assert!(nosy.contains("permission_denied"), "{nosy}");
    let settings = said("settings");
    assert!(!settings.contains("permission_denied") && settings.contains("null"), "{settings}");
    osctl_until(&socket, &["app", "list"], |t| !t.contains(cards));
}
