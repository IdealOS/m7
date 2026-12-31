//! What happens to pages while memory is short, with Servo itself and pages from a
//! server of our own. It needs a GPU (or Mesa's software one, with
//! `EGL_PLATFORM=surfaceless`), so it's run by hand on Linux, each test by itself, as a
//! process can have only one Servo: `cargo test -- --ignored short_of_memory`, and
//! `short_by_one_page` and `short_by_an_old_page`.

use std::io::{Read, Write};

use super::*;
use crate::budget::resident;

/// The most memory pages may hold, for "no room" and "room".
const NONE: u64 = 1;
const PLENTY: u64 = 1 << 40;

/// Holds 4 MB more every 20 ms, up to 1 GB, in buffers Servo doesn't count as its own.
const LEAK: &str = "const kept = []; const more = setInterval(() => {
    kept.push(new Uint8Array(4 << 20).fill(1)); if (kept.length > 255) clearInterval(more); }, 20)";

/// After 3 seconds, holds ever more small objects, which Servo counts.
const OBJECTS: &str = "const kept = []; setTimeout(() => setInterval(() => {
    if (kept.length < 9e6) for (let i = 0; i < 60000; i++) kept.push({ i, s: 'x' + i }); }, 50), 3000)";

/// Holds 600 MB in a script that never ends.
const STUCK: &str = "setTimeout(() => { const kept = [];
    for (;;) if (kept.length < 600) kept.push(new Uint8Array(1 << 20).fill(1)); }, 500)";

/// A server of small pages, each naming its path in its title: its address.
fn site() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            let mut buf = [0; 4096];
            let n = s.read(&mut buf).unwrap_or(0);
            let asked = String::from_utf8_lossy(&buf[..n]);
            let path = asked.split(' ').nth(1).unwrap_or("/");
            let script = match path {
                "/leak" => LEAK,
                "/objects" => OBJECTS,
                "/stuck" => STUCK,
                _ => "",
            };
            let body = format!("<!doctype html><title>{path}</title><p>Page {path}<script>{script}</script>");
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    format!("http://{at}")
}

struct Rig {
    host: Host,
    waker: Waker,
    out: tokio::sync::mpsc::UnboundedReceiver<Out>,
    next: u64,
    /// The events of each `open`, by its request.
    events: Vec<(u64, Value)>,
}

impl Rig {
    fn new() -> Rig {
        let (tx, out) = tokio::sync::mpsc::unbounded_channel();
        let waker = Waker::default();
        let host = Host::new(waker.clone(), tx);
        Rig { host, waker, out, next: 1, events: Vec::new() }
    }

    fn ask(&mut self, method: &str, params: Value) -> u64 {
        let id = self.next;
        self.next += 1;
        self.host.request(id, "app:test", method, params);
        id
    }

    /// Run until `done`, or fail after a while.
    fn until(&mut self, what: &str, mut done: impl FnMut(&Rig) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !done(self) {
            assert!(Instant::now() < end, "never: {what}; {:?}", self.events);
            self.waker.wait(Duration::from_millis(50));
            self.host.run();
            assert_eq!(self.host.over_limit(), None);
            while let Ok(o) = self.out.try_recv() {
                if let Out::Part { id, data, .. } = o {
                    self.events.push((id, data));
                }
            }
        }
    }

    /// Whether request `id`'s events since `from` include `event`.
    fn said(&self, id: u64, from: usize, event: Value) -> bool {
        self.events[from..].iter().any(|(i, e)| *i == id && *e == event)
    }

    /// Open `url` and wait for it to load: the request and the page's id.
    fn open(&mut self, url: &str) -> (u64, String) {
        let from = self.events.len();
        let req = self.ask("open", json!({ "url": url }));
        self.until("open", |r| r.said(req, from, json!({ "event": "load", "load": "complete" })));
        let opened = self.events.iter().find(|(i, e)| *i == req && e["event"] == "opened").unwrap();
        (req, opened.1["id"].as_str().unwrap().to_owned())
    }

    fn at(&self, pid: &str) -> String {
        self.host.pages[pid].url().map(|u| u.path().to_owned()).unwrap_or_default()
    }
}

#[test]
#[ignore = "needs a GPU"]
fn short_of_memory() {
    let site = site();
    let mut r = Rig::new();
    r.host.budget.memory.limit = PLENTY;
    r.host.budget.gpu.limit = PLENTY;
    let (_, _shown) = r.open(&format!("{site}/shown"));
    let (req, pid) = r.open(&format!("{site}/put-away"));
    let loaded = json!({ "event": "load", "load": "complete" });
    let no_room = json!({ "event": "no_room" });

    // Hidden while memory is short: dropped.
    r.ask("visible", json!({ "id": pid, "visible": false }));
    r.host.pages.get_mut(&pid).unwrap().hidden = Some(Instant::now() - dropped::HIDDEN_FOR);
    r.host.budget.memory.limit = NONE;
    r.until("dropped", |r| r.host.pages[&pid].live.is_none());

    // Shown again with no room: the app is told, and nothing is loaded.
    let from = r.events.len();
    r.ask("visible", json!({ "id": pid, "visible": true }));
    r.until("no room", |r| r.said(req, from, no_room.clone()));
    assert!(r.host.pages[&pid].live.is_none());
    // Tried again: the same.
    let from = r.events.len();
    r.ask("reload", json!({ "id": pid }));
    r.until("still no room", |r| r.said(req, from, no_room.clone()));
    // With room, it's back where it was.
    let from = r.events.len();
    r.host.budget.memory.limit = PLENTY;
    r.ask("reload", json!({ "id": pid }));
    r.until("loaded again", |r| r.said(req, from, loaded.clone()));
    assert_eq!(r.at(&pid), "/put-away");

    // With room, the page before is kept; without, it isn't, and Back loads it.
    r.until("past pages stay, with room", |r| r.host.keeps_past);
    r.host.budget.memory.limit = resident().unwrap() * 3 / 2;
    r.until("past pages go", |r| !r.host.keeps_past);
    let from = r.events.len();
    r.ask("navigate", json!({ "id": pid, "url": format!("{site}/next") }));
    r.until("the next page", |r| r.said(req, from, loaded.clone()) && r.at(&pid) == "/next");
    let from = r.events.len();
    r.ask("back", json!({ "id": pid }));
    r.until("back, loaded afresh", |r| r.said(req, from, loaded.clone()) && r.at(&pid) == "/put-away");
    r.host.budget.memory.limit = PLENTY;
    r.until("past pages stay", |r| r.host.keeps_past);
    let from = r.events.len();
    r.ask("forward", json!({ "id": pid }));
    r.until("forward", |r| r.said(req, from, loaded.clone()) && r.at(&pid) == "/next");
    let from = r.events.len();
    r.ask("back", json!({ "id": pid }));
    r.until("back at once", |r| r.at(&pid) == "/put-away");
    assert!(!r.said(req, from, loaded), "it was kept, so nothing loaded");
}

/// Over the limit, the page that grew is stopped and said to be, and the others stay;
/// it's loaded again only when asked for. When a stuck page can't be told from the
/// others, browser-host is to exit.
#[test]
#[ignore = "needs a GPU"]
fn short_by_one_page() {
    let mut r = Rig::new();
    let site = site();
    r.host.budget.gpu.limit = PLENTY;
    let (_, one) = r.open(&format!("{site}/one"));
    let (_, two) = r.open(&format!("{site}/two"));
    let start = resident().unwrap();
    r.host.budget.memory.limit = start + (60 << 20);
    r.host.budget.memory.hard = start + (400 << 20);
    let (req, leak) = r.open(&format!("{site}/leak"));
    let stopped = json!({ "event": "stopped" });
    r.until("stopped", |r| r.said(req, 0, stopped.clone()));
    assert!(r.host.pages[&leak].live.is_none());
    let (left, over) = (Instant::now() + STOP_WAIT, |r: &mut Rig| r.host.over_limit());
    while Instant::now() < left + Duration::from_secs(1) {
        r.until("a turn", |_| true);
        r.waker.wait(Duration::from_millis(50));
        r.host.run();
        assert_eq!(over(&mut r), None, "stopping it was enough");
    }
    assert!(resident().unwrap() < start + (60 << 20), "{} MB left", resident().unwrap() >> 20);
    assert!(r.host.pages[&one].live.is_some() && r.host.pages[&two].live.is_some());

    // Put away and shown again, it stays stopped; reload loads it.
    r.ask("visible", json!({ "id": leak, "visible": false }));
    r.ask("visible", json!({ "id": leak, "visible": true }));
    assert!(r.host.pages[&leak].wanted.is_none());
    let from = r.events.len();
    r.ask("navigate", json!({ "id": leak, "url": format!("{site}/tame") }));
    r.until("loaded again", |r| {
        r.said(req, from, json!({ "event": "load", "load": "complete" })) && r.at(&leak) == "/tame"
    });

    r.host.budget.memory.hard = resident().unwrap() + (300 << 20);
    r.ask("navigate", json!({ "id": leak, "url": format!("{site}/stuck") }));
    let end = Instant::now() + Duration::from_secs(20);
    while over(&mut r).is_none() {
        assert!(Instant::now() < end, "it should give up: {} MB", resident().unwrap() >> 20);
        r.waker.wait(Duration::from_millis(50));
        r.host.run();
    }
}

/// An old page that starts growing is the one stopped, not the last that loaded.
#[test]
#[ignore = "needs a GPU"]
fn short_by_an_old_page() {
    let mut r = Rig::new();
    let site = site();
    r.host.budget.gpu.limit = PLENTY;
    let (req, _old) = r.open(&format!("{site}/objects"));
    let (_, new) = r.open(&format!("{site}/new"));
    let start = resident().unwrap();
    r.host.budget.memory.limit = start + (40 << 20);
    r.host.budget.memory.hard = start + (300 << 20);
    r.until("stopped", |r| r.said(req, 0, json!({ "event": "stopped" })));
    assert!(r.host.pages[&new].live.is_some());
}
