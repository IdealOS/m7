//! The app that app-host's WebAssembly tests run. Which test it is comes in as the
//! app's id. Each checks its own answers, and exits with 0 or says what's wrong.

use std::cell::{Cell, RefCell};

wit_bindgen::generate!({ world: "app-with-workers", path: "../../../../sdk/wit" });

use moxon::app::host::{self, Level};

thread_local! {
    static TEST: RefCell<String> = const { RefCell::new(String::new()) };
    static SEEN: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static WINDOW: Cell<u64> = const { Cell::new(0) };
}

struct App;
export!(App);

fn request(id: u64, to: &str, method: &str, params: &str) {
    host::request(id, to, method, params, None);
}

impl Guest for App {
    fn start(app: Option<String>) {
        let test = app.unwrap_or_default();
        match test.as_str() {
            "bus" => {
                request(1, "svc", "echo", r#"{"a":[1,"two"]}"#);
                request(2, "svc", "fail", "null");
                host::stream(3, "svc", "count", "3");
                host::set_timer(4, 5.0);
                host::set_timer(5, 1.0);
                host::clear_timer(5);
                host::stream(6, "svc", "forever", "null");
            }
            "idle" => host::log(Level::Warn, "nothing to do"),
            "std" => standard_library(),
            "exit" => std::process::exit(1),
            "panic" => panic!("on purpose"),
            "panic-later" => host::set_timer(1, 1.0),
            "loop" => host::set_timer(1, 1.0),
            "sleep" => std::thread::sleep(std::time::Duration::from_secs(3600)),
            "memory" => memory(),
            "files" => {
                assert!(std::fs::read("/etc/passwd").is_err());
                assert!(std::fs::write("/tmp/x", "x").is_err());
                assert!(std::fs::read_dir("/").is_err());
                host::exit(0);
            }
            // Granted Notes and nothing else (tests/permissions.rs).
            "org.example.grants" => {
                request(1, "db", "create", r#"{"type":"Note","data":{"n":1}}"#);
                request(2, "db", "create", r#"{"type":"Secret","data":{}}"#);
            }
            "jobs" => {
                assert!(host::cores() >= 1);
                for n in 0..20 {
                    host::job(n, format!("double {n}").as_bytes());
                }
                host::job(20, b"");
                host::job(21, b"bus");
                host::job(22, b"panic");
                host::job(23, b"double cancelled");
                host::cancel(23);
            }
            "jobs-idle" => {}
            "sound" => host::sound(1),
            "paint" => {
                host::surface(2, "mine");
                host::stream(1, "compositor", "open_window", r#"{"title":"Paint","width":300,"height":160}"#);
            }
            // Anything else is an installed app with a window.
            _ => host::stream(1, "compositor", "open_window", r#"{"title":"Wasm","width":300,"height":160}"#),
        }
        TEST.set(test);
    }

    fn work(input: Vec<u8>) -> Vec<u8> {
        let job = String::from_utf8(input).unwrap();
        // Each instance does as many jobs as come its way, and was never started.
        assert_eq!(TEST.take(), "");
        match job.split_once(' ').unwrap_or((&job, "")) {
            ("double", what) => format!("{what}{what}").into_bytes(),
            ("wait", ms) => {
                std::thread::sleep(std::time::Duration::from_millis(ms.parse().unwrap()));
                b"waited".to_vec()
            }
            ("loop", _) => loop {
                std::hint::black_box(&job);
            },
            ("memory", _) => {
                fill();
                panic!("full");
            }
            ("bus", _) => {
                request(1, "svc", "echo", "null");
                Vec::new()
            }
            ("panic", _) => explode(),
            _ => Vec::new(),
        }
    }

    fn dispatch(id: u64, kind: String, data: String) {
        TEST.with_borrow(|test| match test.as_str() {
            "bus" => bus(id, &kind, &data),
            "org.example.grants" => match (id, kind.as_str()) {
                (1, "ok") => {}
                (2, "err") => {
                    assert!(data.contains("permission_denied"), "{data}");
                    host::exit(0);
                }
                _ => panic!("{id} {kind} {data}"),
            },
            "paint" => paint(id, &kind, &data),
            "sound" => sound(id, &kind, &data),
            "jobs" => jobs(id, &kind, &data),
            "panic-later" => explode(),
            "loop" => loop {
                std::hint::black_box(id);
            },
            _ => window(id, &kind, &data),
        });
    }
}

#[inline(never)]
fn explode() -> ! {
    let none: Option<u32> = std::hint::black_box(None);
    panic!("{}", none.expect("on purpose, later"));
}

/// Every job's answer, whatever order they come in.
fn jobs(id: u64, kind: &str, data: &str) {
    let output = host::output(id);
    match (id, kind) {
        (0..20, "ok") => assert_eq!(output, format!("{id}{id}").as_bytes()),
        (20, "ok") => assert!(output.is_empty()),
        (21, "err") => assert!(data.contains("a worker can only compute"), "{data}"),
        (22, "err") => assert!(data.contains("unreachable") && data.contains("::explode"), "{data}"),
        _ => panic!("{id} {kind} {data}"),
    }
    assert!(host::output(id).is_empty(), "taken twice");
    let done = SEEN.with_borrow_mut(|seen| {
        seen.push(kind.to_owned());
        seen.len() == 23
    });
    if done {
        host::exit(0);
    }
}

/// Sound of its own, 20 ms at a time: each sample is its place in the answer.
fn sound(id: u64, kind: &str, data: &str) {
    assert_eq!(id, 1);
    match (kind, data) {
        ("part", r#"{"frames":20,"kind":"more","rate":1000}"#) => {
            // Half a frame: said in the log, and otherwise nothing.
            host::play(1, &[9.0]);
            let all: Vec<f32> = (0..40).map(|n| n as f32).collect();
            host::play(1, &all[..10]);
            host::play(1, &all[10..]);
        }
        // Another output, and quiet from here on.
        ("part", r#"{"frames":40,"kind":"more","rate":2000}"#) => {}
        ("end", "") => host::exit(0),
        _ => panic!("{kind} {data}"),
    }
}

/// Every kind of answer, then cancel the stream that has no end.
fn bus(id: u64, kind: &str, data: &str) {
    if id == 6 && kind == "part" && SEEN.with_borrow(|s| s.iter().any(|s| s.starts_with("6 "))) {
        return;
    }
    let done = SEEN.with_borrow_mut(|seen| {
        seen.push(format!("{id} {kind} {data}"));
        seen.sort();
        seen.len() == 8
    });
    if !done {
        return;
    }
    host::cancel(6);
    SEEN.with_borrow(|seen| {
        let want = [
            r#"1 ok {"a":[1,"two"]}"#,
            r#"2 err {"code":"nope","message":"no"}"#,
            "3 end null",
            "3 part 0",
            "3 part 1",
            "3 part 2",
            "4 timer ",
        ];
        assert_eq!(seen[..7], want);
        assert!(seen[7].starts_with("6 part "), "{seen:?}");
    });
    host::exit(7);
}

/// What Rust's standard library needs from WASI.
fn standard_library() {
    println!("a line\nand another");
    print!("half a ");
    println!("line");
    eprintln!("a complaint");
    let began = std::time::Instant::now();
    std::thread::sleep(std::time::Duration::from_millis(5));
    assert!(began.elapsed().as_millis() >= 5);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
    assert!(now.as_secs() > 1_700_000_000);
    let map: std::collections::HashMap<_, _> = [(1, "one"), (2, "two")].into();
    assert_eq!(map[&2], "two");
    assert_eq!(std::env::vars().count() + std::env::args().count(), 0);
    let mut line = String::new();
    assert_eq!(std::io::stdin().read_line(&mut line).unwrap(), 0);
    print!("no newline");
    host::exit(0);
}

/// Takes memory until there's no more.
fn memory() {
    host::exit(fill() as i32);
}

/// How many blocks of 16 MB there's room for.
fn fill() -> usize {
    let mut all: Vec<Vec<u8>> = Vec::new();
    loop {
        let mut more = Vec::new();
        if more.try_reserve_exact(16 << 20).is_err() {
            return all.len();
        }
        all.push(more);
        assert!(all.len() < 100, "no limit");
    }
}

/// A window with a count of Notes and a button that adds one, as `tests/e2e.rs` has.
/// Closed, it ends the app.
fn window(id: u64, kind: &str, data: &str) {
    match (id, kind) {
        (1, "part") if data.contains(r#""kind":"opened""#) => {
            opened(data);
            commit(
                r#"{"op":"create","id":2,"type":"vstack","props":{"padding":10,"gap":8}},
                {"op":"create","id":3,"type":"label","props":{"text":"Notes: 0"}},
                {"op":"create","id":4,"type":"button","props":{"label":"Add"}},
                {"op":"insert","parent":1,"child":2,"index":0},
                {"op":"insert","parent":2,"child":3,"index":0},
                {"op":"insert","parent":2,"child":4,"index":1},
                {"op":"listen","id":4,"events":["click"]}"#,
            );
        }
        (1, "part") if data.contains(r#""kind":"event""#) => {
            request(99, "db", "create", r#"{"type":"Note","data":{"n":1}}"#);
        }
        (1, "part") if data.contains(r#""kind":"close""#) => host::cancel(1),
        (99, "ok") => request(100, "db", "query", r#"{"type":"Note"}"#),
        (100, "ok") => {
            let notes = data.matches(r#""type":"Note""#).count();
            commit(&format!(r#"{{"op":"set","id":3,"props":{{"text":"Notes: {notes}"}}}}"#));
        }
        (_, "err") => host::log(Level::Error, data),
        _ => {}
    }
}

/// A window of the app's own pixels, as `tests/e2e.rs` has: one colour, and another
/// once it's been clicked.
fn paint(id: u64, kind: &str, data: &str) {
    match (id, kind) {
        (1, "part") if data.contains(r#""kind":"opened""#) => {
            opened(data);
            commit(
                r#"{"op":"create","id":2,"type":"vstack","props":{"grow":1}},
                {"op":"create","id":3,"type":"surface","props":{"id":"mine","grow":1}},
                {"op":"insert","parent":1,"child":2,"index":0},
                {"op":"insert","parent":2,"child":3,"index":0}"#,
            );
        }
        (1, "part") if data.contains(r#""kind":"close""#) => {
            host::cancel(2);
            host::cancel(1);
        }
        (2, "part") if data.contains(r#""kind":"size""#) => {
            // The wrong size: said in the log, and otherwise nothing.
            host::draw(2, 2, 2, &[0; 4]);
            host::draw(2, 2, 1, &[10, 20, 30, 255].repeat(2));
        }
        (2, "part") if data.contains(r#""pressed":true"#) => {
            host::draw(2, 1, 1, &[40, 50, 60, 255]);
        }
        (_, "err") => panic!("{id} {data}"),
        _ => {}
    }
}

/// Note which window opened.
fn opened(data: &str) {
    let (_, rest) = data.split_once(r#""window":"#).unwrap();
    let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap();
    WINDOW.set(rest[..end].parse().unwrap());
}

fn commit(ops: &str) {
    request(10, "compositor", "commit", &format!(r#"{{"window":{},"ops":[{ops}]}}"#, WINDOW.get()));
}
