//! How long Mail takes with a big mailbox: from deleting or archiving the open
//! thread until its row is gone, and from clicking a thread until its HTML shows.
//!
//! cargo run --release -p app-host --example mail-bench -- [--threads N] [--rounds N] [--email FILE.html] [SOURCES]
//!
//! Everything runs in this process with no display: a broker, dbd on a database of
//! N threads (10,000, as many as Mail lists) made in a temporary directory, maild
//! with a pretend Gmail account that has the ones clicked, the compositor's desktop
//! and Mail (SOURCES, apps/mail/dist/sources.json by default: `node
//! tools/build-app.ts apps/mail`). Times are medians and the slowest, in ms. A
//! thread is there once the desktop has laid it out; painting isn't counted.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bus_client::Client;
use compositor::desktop::Desktop;
use compositor::input::Input;
use compositor::{bus, demo};
use db::live::Watches;
use maild::gmail::Gmail;
use protocol::db::{Direction, Query};
use serde_json::{Map, Value, json};

type Error = Box<dyn std::error::Error>;

const ME: &str = "you@example.com";
/// How many of the user's labels there are, each a mailbox with an unread count.
const LABELS: usize = 30;
/// How long one step may take.
const PATIENCE: Duration = Duration::from_secs(40);

struct Bench {
    desktop: Desktop,
    bridge: bus::Bridge,
}

fn main() -> Result<(), Error> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let (mut threads, mut rounds) = (10_000, 8);
    let mut email = PathBuf::from("fixtures/html/perf/digest.html");
    let mut sources = PathBuf::from("apps/mail/dist/sources.json");
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut value = || args.next().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--threads" => threads = value()?.parse()?,
            "--rounds" => rounds = value()?.parse()?,
            "--email" => email = value()?.into(),
            _ => sources = a.into(),
        }
    }
    let dir = std::env::temp_dir().join(format!("mail-bench-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let result = run(&dir, threads.max(rounds * 5 + 20), rounds, &std::fs::read_to_string(email)?, &sources);
    let _ = std::fs::remove_dir_all(&dir);
    result?;
    // The services still run on their threads: just end.
    std::process::exit(0)
}

fn run(dir: &Path, threads: usize, rounds: usize, html: &str, sources: &Path) -> Result<(), Error> {
    let fake = Arc::new(maild::fake::Fake::new(ME));
    for i in 0..LABELS {
        fake.add_label(&format!("Label_{i}"), &format!("Folder {i}"), None);
    }
    let path = dir.join("bench.db");
    let mut store = db::Store::open(&path)?;
    seed(&mut store, &fake, threads, rounds * 5 + 20, html)?;
    println!("{threads} threads, {LABELS} labels, {} KB of HTML each:", html.len() / 1024);
    live_query(&mut store, rounds)?;

    let socket = dir.join("bus.sock");
    let (ready_tx, ready) = std::sync::mpsc::channel();
    let services = socket.clone();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime");
        tokio::task::LocalSet::new().block_on(&rt, async move {
            let listener = tokio::net::UnixListener::bind(&services).expect("a socket");
            tokio::spawn(busd::serve(listener, Box::new(busd::AllowAll), None));
            let claim = async |name: &str| {
                let client = Client::connect(&services).await.expect("the bus");
                client.claim(name).await.expect("the name");
                client
            };
            let config = dbd::Config::beside(&path);
            tokio::spawn(dbd::serve(claim(protocol::db::SERVICE).await, store, config));
            let mail = claim(protocol::mail::SERVICE).await;
            tokio::task::spawn_local(maild::serve(mail, maild::Source::Fake(fake)));
            let _ = ready_tx.send(());
            std::future::pending::<()>().await;
        });
    });
    ready.recv()?;

    let bridge =
        bus::connect_with(Some(socket.clone()), || {}).ok_or("the compositor couldn't reach the bus")?;
    let (w, h) = (1280.0, 800.0);
    let mut desktop = Desktop::new(w, h);
    desktop.scene.apply_all(demo::build(w, h, 0));
    desktop.set_screen(w, h);
    let mut b = Bench { desktop, bridge };
    let program = app_host::runtime::Program::read(sources)?;
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime");
        let ended = tokio::task::LocalSet::new().block_on(&rt, async move {
            let client = Client::connect(&socket).await.map_err(|e| e.to_string())?;
            app_host::runtime::run_program_with(client, program, None, None).await
        });
        log::warn!("Mail ended: {ended:?}");
    });
    let ms = b.until("the threads", |b| b.shows("Subject 0"))?;
    println!("  Mail opens                      {ms:7.0}");
    b.serve_for(Duration::from_secs(3));

    // Each thread clicked is unread, so opening it marks it read too.
    let (mut open, mut quick, mut trash, mut archive) = (vec![], vec![], vec![], vec![]);
    let mut next = 0;
    b.click("Subject 0")?;
    b.until("the first email", |b| b.shows("Body 0"))?;
    for _ in 0..rounds {
        b.serve_for(Duration::from_millis(1500));
        // Opened at leisure, then the next the moment that one shows.
        for times in [&mut open, &mut quick] {
            next += 1;
            b.click(&format!("Subject {next}"))?;
            times.push(b.until("an email", |b| b.shows(&format!("Body {next}")))?);
        }
        for (button, times) in [("Trash", &mut trash), ("Archive", &mut archive)] {
            b.serve_for(Duration::from_millis(1500));
            let gone = format!("Subject {next}");
            b.click(button)?;
            times.push(b.until("the row to go", |b| !b.shows(&gone))?);
            // The one after it opens.
            next += 1;
            b.until("the next email", |b| b.shows(&format!("Body {next}")))?;
        }
    }
    report("a thread opens", &mut open);
    report("another opens straight after", &mut quick);
    report("trashed, its row goes", &mut trash);
    report("archived, its row goes", &mut archive);
    Ok(())
}

/// What one thread's change costs dbd while Mail lists them all.
fn live_query(store: &mut db::Store, rounds: usize) -> Result<(), Error> {
    let q = Query {
        order_by: vec![protocol::db::OrderBy("date".into(), Direction::Desc)],
        limit: Some(10_000),
        ..Query::all("Thread")
    };
    let mut watches = Watches::new(store)?;
    watches.add(store, 1, q.clone(), &mut |_, _| ())?;
    let last = store.query(&Query { limit: Some(1), ..q })?.remove(0);
    let mut times = Vec::new();
    for i in 0..rounds {
        let patch = json!({"unread": i % 2}).as_object().cloned().expect("an object");
        store.update(&last.id, &patch, "bench")?;
        let started = Instant::now();
        watches.refresh(store, &mut |_, _| ())?;
        times.push(started.elapsed().as_secs_f64() * 1e3);
    }
    report("dbd: one thread changed", &mut times);
    Ok(())
}

fn report(what: &str, times: &mut [f64]) {
    times.sort_by(f64::total_cmp);
    println!("  {what:<30}  {:7.0}  slowest {:5.0}", times[times.len() / 2], times[times.len() - 1]);
}

/// `threads` threads of one email each, newest first; Gmail has the first `real`.
fn seed(
    store: &mut db::Store,
    fake: &maild::fake::Fake,
    threads: usize,
    real: usize,
    html: &str,
) -> Result<(), Error> {
    let now = maild::sync::now_ms();
    let limits = simplehtml::Limits::default();
    for i in (0..threads).rev() {
        let date = now - (i as i64 + 1) * 600_000;
        let label = format!("Label_{}", i % LABELS);
        let mut labels = vec!["INBOX", "IMPORTANT", label.as_str()];
        if i < real || i % 5 == 0 {
            labels.push("UNREAD");
        }
        let (from, subject) = (format!("Sender {i}"), format!("Subject {i}"));
        let address = format!("sender{i}@example.com");
        let (id, thread) = if i < real {
            let m = fake.deliver_at(&format!("{from} <{address}>"), &subject, "Hello.", date, &labels, None);
            (m.id, m.thread_id)
        } else {
            (format!("old{i}"), format!("oldthread{i}"))
        };
        let mut email = json!({
            "gmailId": id, "threadId": thread, "messageId": format!("<{i}@example.com>"),
            "from": {"name": from, "address": address}, "to": [{"address": ME}], "date": date,
            "subject": subject, "snippet": "Hello, this is how the message starts, on one line.",
            "text": "Hello.", "labels": labels, "gmailLabels": labels, "read": !labels.contains(&"UNREAD"),
        });
        if i < real {
            let page = format!("<h1>Body {i}</h1>{html}");
            email["htmlTree"] = serde_json::to_value(simplehtml::normalize_with(&page, &limits))?;
        }
        let email = email.as_object().expect("an object");
        let doc = store.create("Email", email, "service:mail")?;
        let sum = maild::sync::thread_data(&thread, &[doc]);
        store.create("Thread", &sum, "service:mail")?;
    }
    let mut put = |t: &str, v: Value| {
        let data: Map<String, Value> = v.as_object().cloned().expect("an object");
        store.create(t, &data, "service:mail").map(|_| ())
    };
    for l in fake.labels().map_err(|e| e.to_string())? {
        put("Label", json!({"gmailId": l.id, "name": l.name, "kind": l.kind}))?;
    }
    let history = fake.profile().map_err(|e| e.to_string())?.history_id;
    put(
        "MailAccount",
        json!({"address": ME, "historyId": history, "lastSync": now, "backfill": {"off": true}}),
    )?;
    Ok(())
}

impl Bench {
    fn serve(&mut self) -> bool {
        let calls: Vec<_> = self.bridge.calls().collect();
        let any = !calls.is_empty();
        for call in calls {
            self.bridge.send(self.desktop.call(call));
        }
        self.desktop.tick(Instant::now());
        any
    }

    fn serve_for(&mut self, time: Duration) {
        let until = Instant::now() + time;
        while Instant::now() < until {
            if self.serve() {
                self.desktop.draw_list();
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Whether any text laid out says exactly `text`.
    fn shows(&mut self, text: &str) -> bool {
        self.desktop.draw_list().layers.iter().flat_map(|l| &l.texts).any(|t| t.text == text)
    }

    /// Serve until `done`, looking after each change; how long it took, in ms.
    fn until(&mut self, what: &str, done: impl Fn(&mut Bench) -> bool) -> Result<f64, Error> {
        let started = Instant::now();
        let mut look = true;
        loop {
            if look && done(self) {
                return Ok(started.elapsed().as_secs_f64() * 1e3);
            }
            if started.elapsed() > PATIENCE {
                let list = self.desktop.draw_list();
                let texts: Vec<&str> =
                    list.layers.iter().flat_map(|l| &l.texts).map(|t| t.text.as_str()).take(200).collect();
                return Err(format!("waited too long for {what}; the desktop says {texts:?}").into());
            }
            look = self.serve();
            if !look {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    /// Where `text` is, if it's laid out: the last, as "Trash" is a mailbox too,
    /// drawn before the button.
    fn find(&mut self, text: &str) -> Option<compositor::scene::Rect> {
        self.desktop
            .draw_list()
            .layers
            .iter()
            .flat_map(|l| &l.texts)
            .rfind(|t| t.text == text)
            .map(|t| t.rect)
    }

    fn click(&mut self, text: &str) -> Result<(), Error> {
        // A row further down the list, or below its edge: scroll to it.
        let mut found = self.find(text);
        for _ in 0..20 {
            if found.is_some_and(|r| r.y < 600.0) {
                break;
            }
            for input in [Input::MotionTo { x: 400.0, y: 500.0 }, Input::Scroll { dx: 0.0, dy: 156.0 }] {
                let outs = self.desktop.input(input).1;
                self.bridge.send(outs);
            }
            self.serve_for(Duration::from_millis(300));
            found = self.find(text);
        }
        let r = found.ok_or(format!("nothing says {text:?}"))?;
        let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        for input in
            [Input::MotionTo { x, y }, Input::Button { pressed: true }, Input::Button { pressed: false }]
        {
            let outs = self.desktop.input(input).1;
            self.bridge.send(outs);
        }
        Ok(())
    }
}
