//! session's `logs` with real processes: session starts busd, permd and dbd, and
//! three stand-in apps. What the talker prints reaches the system log tagged with
//! its id, and `osctl app logs` reads it back as records (a stack trace's lines
//! kept with their record), following what it prints next with `--follow yes`.
//! An app may read another's logs only with `inspect_logs`.
//!
//! Needs session, busd, permd and dbd next to osctl's binary, which `cargo test
//! --workspace` (and `make test`) builds.

use std::io::{BufRead, BufReader};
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

fn osctl(socket: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_osctl"));
    cmd.arg("--socket").arg(socket).args(args).env_remove("IDEALOS_BUS_FD");
    cmd
}

/// Run osctl until what it prints contains `want` (the services are starting,
/// and the talker printing), and return that.
fn osctl_until(socket: &Path, args: &[&str], want: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let out = osctl(socket, args).output().unwrap();
        let text =
            format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if out.status.success() && text.contains(want) {
            return text;
        }
        assert!(Instant::now() < deadline, "osctl {args:?} never said {want:?}: {text}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Wait until the file at `path` contains `want`, and return it.
fn wait_for(path: &Path, want: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        if text.contains(want) {
            return text;
        }
        assert!(Instant::now() < deadline, "{} never said {want:?}: {text}", path.display());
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
fn logs_keeps_what_each_app_prints_for_those_allowed_to_read_it() {
    // Short: Unix socket paths are limited to about 100 bytes on macOS.
    let dir = std::env::temp_dir().join(format!("logs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("data")).unwrap();
    let socket = dir.join("bus.sock");
    let bin = env!("CARGO_BIN_EXE_osctl");
    let d = dir.display();

    // The talker prints as app-host does (a record, a stack trace's further lines
    // after tabs) and as anything else does, then once more when told to.
    let talker = dir.join("talker.sh");
    std::fs::write(
        &talker,
        format!(
            "echo 'INFO hello'\n\
             printf 'ERROR TypeError: boom\\n\\t    at f (app.js:3)\\n' >&2\n\
             echo 'plain line'\n\
             until [ -f {d}/more ]; do sleep 0.05; done\n\
             echo 'WARN more'\n\
             exec sleep 1000\n"
        ),
    )
    .unwrap();
    // A handed connection belongs to one process, so each of these waits for its
    // grants (the go file) before its one osctl: nosy may reach session but not
    // read others' logs; the inspector may.
    let asker = |name: &str| {
        let path = dir.join(format!("{name}.sh"));
        std::fs::write(
            &path,
            format!(
                "until [ -f {d}/go ]; do sleep 0.05; done\n\
                 {bin} bus call session logs '{{\"app\": \"org.example.talker\"}}' >> {d}/{name}.out 2>&1\n\
                 exec sleep 1000\n"
            ),
        )
        .unwrap();
        path
    };
    let (nosy, inspector) = (asker("nosy"), asker("inspector"));
    let conf = dir.join("session.conf");
    std::fs::write(
        &conf,
        format!(
            "bus        always  bus=broker                     {busd} --socket {socket}\n\
             perm       always  bus=system                     {permd}\n\
             db         always  bus=system                     {dbd}\n\
             talker     always  bus=app:org.example.talker     /bin/sh {talker}\n\
             nosy       always  bus=app:org.example.nosy       /bin/sh {nosy}\n\
             inspector  always  bus=app:org.example.inspector  /bin/sh {inspector}\n",
            busd = sibling("busd").display(),
            permd = sibling("permd").display(),
            dbd = sibling("dbd").display(),
            socket = socket.display(),
            talker = talker.display(),
            nosy = nosy.display(),
            inspector = inspector.display(),
        ),
    )
    .unwrap();
    let system_log = dir.join("session.log");
    // The "apps" are shell scripts writing beside them, which their sandboxes
    // (on Linux) would rightly refuse; this test is about what session does.
    let child = Command::new(sibling("session"))
        .arg(&conf)
        .env("IDEALOS_NO_SANDBOX", "1")
        .env("XDG_DATA_HOME", dir.join("data"))
        .stderr(std::fs::File::create(&system_log).unwrap())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let session = Session { child, dir: dir.clone() };

    // A tool reads the talker's records.
    let args = ["app", "logs", "org.example.talker"];
    let text = osctl_until(&socket, &args, "plain line");
    let lines: Vec<&str> = text.lines().collect();
    // Past the time; a further line's indent goes too.
    let level_and_text =
        |line: &str| line.split_once(' ').map(|(_, rest)| rest.trim_start().to_owned()).unwrap();
    let records: Vec<String> = lines.iter().map(|l| level_and_text(l)).collect();
    assert!(records[0].starts_with("session started (pid "), "{text}");
    assert_eq!(
        records[1..],
        ["info    hello", "error   TypeError: boom", "at f (app.js:3)", "print   plain line",],
        "{text}"
    );
    // And the system log has every line, tagged with the app's id.
    let log = wait_for(&system_log, "org.example.talker: plain line");
    assert!(log.contains("org.example.talker: INFO hello\n"), "{log}");
    assert!(log.contains("org.example.talker: \t    at f (app.js:3)\n"), "{log}");

    // Following: what's kept, then what the talker prints next.
    let mut follow = osctl(&socket, &["app", "logs", "org.example.talker", "--follow", "yes"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(follow.stdout.take().unwrap());
    let mut line = String::new();
    while !line.contains("plain line") {
        line.clear();
        assert!(out.read_line(&mut line).unwrap() > 0, "the stream ended early");
    }
    std::fs::write(dir.join("more"), "").unwrap();
    line.clear();
    out.read_line(&mut line).unwrap();
    assert!(line.ends_with("warn    more\n"), "{line:?}");
    let _ = follow.kill();
    let _ = follow.wait();

    // Both apps may reach session; only the inspector may read others' logs.
    for app in ["org.example.nosy", "org.example.inspector"] {
        osctl_until(&socket, &["perm", "grant", app, r#"{"capability": "service:session"}"#], "");
    }
    osctl_until(
        &socket,
        &["perm", "grant", "org.example.inspector", r#"{"capability": "inspect_logs"}"#],
        "",
    );
    // session and the broker follow permd's table as it's published: a moment.
    std::thread::sleep(Duration::from_millis(500));
    std::fs::write(dir.join("go"), "").unwrap();
    let refused = wait_for(&dir.join("nosy.out"), "permission_denied");
    assert!(refused.contains("inspect_logs"), "{refused}");
    let read = wait_for(&dir.join("inspector.out"), "records");
    let read: serde_json::Value = serde_json::from_str(&read).unwrap();
    let texts: Vec<&str> =
        read["records"].as_array().unwrap().iter().map(|r| r["text"].as_str().unwrap()).collect();
    assert!(texts.contains(&"hello") && texts.contains(&"more"), "{texts:?}");
    drop(session);
}
