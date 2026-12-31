//! Each app's logs, for `logs` (see `protocol::session`).
//!
//! session gives every app it starts its own pipe for stdout and stderr. A thread
//! per app reads it, copies each line to session's own stderr as `APP: line` (the
//! system log, see `log.rs`), and keeps the app's records in a [`Store`], the
//! newest [`MAX_LOG_RECORDS`] of them, across restarts.
//!
//! app-host prints a record as `LEVEL message` and each further line of it after
//! a tab (see `app_host::logline`), so a stack trace stays one record. Any other
//! line is a record of its own, of level `print`.
//!
//! A record's further lines can come in a later read than its first: a shell's
//! printf flushes at each newline, a write past `PIPE_BUF` may land in pieces,
//! and a read takes at most 8 KiB. So the reader holds back the newest record
//! until its next line, the end of the pipe, or [`HOLD`] with nothing more to
//! read, and only then keeps it; what's kept is never changed after.
//!
//! A `logs` request answers with what's kept; streamed, it sends that first and
//! then whatever arrives, from the main loop's [`Followers::poll`], until
//! cancelled. An app may read its own logs, an app with `inspect_logs` any app's,
//! and system services and tools anyone's.

use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use protocol::bus::{BusError, Sender, code};
use protocol::session::{
    LogLevel, LogRecord, LogsParams, LogsResult, MAX_LOG_BYTES, MAX_LOG_RECORD_BYTES, MAX_LOG_RECORDS,
};
use serde_json::Value;

/// Most `logs` streams open at once, across every caller.
pub const MAX_FOLLOWERS: usize = 16;

/// How long the reader waits for more of the newest record before keeping it.
pub const HOLD: std::time::Duration = std::time::Duration::from_millis(50);

/// The store, shared by the main loop and the threads reading apps' pipes.
pub type Shared = Arc<Mutex<Store>>;

/// Lock `store`. A reader thread never panics holding it, but if one did, what
/// it held is still records, so carry on with them.
pub fn lock(store: &Shared) -> MutexGuard<'_, Store> {
    store.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Every app's newest records.
#[derive(Default)]
pub struct Store {
    apps: HashMap<String, AppLog>,
}

#[derive(Default)]
struct AppLog {
    records: VecDeque<LogRecord>,
    /// Bytes of text in `records`.
    bytes: usize,
    next_seq: u64,
}

impl Store {
    /// Keep a record of `app`'s, dropping its oldest past the limits.
    pub fn push(&mut self, app: &str, level: LogLevel, text: String, at_ms: u64) {
        let log = self.apps.entry(app.to_owned()).or_default();
        let text = cut(text);
        log.bytes += text.len();
        log.records.push_back(LogRecord { seq: log.next_seq, at_ms, level, text });
        log.next_seq += 1;
        while log.records.len() > MAX_LOG_RECORDS || log.bytes > MAX_LOG_BYTES {
            let old = log.records.pop_front().expect("over a limit, so not empty");
            log.bytes -= old.text.len();
        }
    }

    /// `app`'s records numbered `from` or later.
    pub fn since(&self, app: &str, from: u64) -> Vec<LogRecord> {
        self.apps
            .get(app)
            .map(|log| log.records.iter().filter(|r| r.seq >= from).cloned().collect())
            .unwrap_or_default()
    }

    /// The number `app`'s next record will get.
    pub fn next_seq(&self, app: &str) -> u64 {
        self.apps.get(app).map_or(0, |log| log.next_seq)
    }
}

/// `text`, cut to [`MAX_LOG_RECORD_BYTES`] at a character boundary.
fn cut(mut text: String) -> String {
    const MORE: &str = "…";
    if text.len() <= MAX_LOG_RECORD_BYTES {
        return text;
    }
    let mut end = MAX_LOG_RECORD_BYTES - MORE.len();
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text.push_str(MORE);
    text
}

/// Turns what one app prints into records, a read at a time.
#[derive(Default)]
pub struct Parser {
    /// The start of a line whose newline hasn't arrived yet.
    partial: Vec<u8>,
    /// The newest record, held back while further lines of it may yet arrive.
    held: Option<(LogLevel, String)>,
    /// The level of the last record, for a further line that arrives after its
    /// record was let go (see [`Parser::flush`]).
    last: Option<LogLevel>,
}

/// What a read gave: whole records, and the lines they came from, for the
/// system log.
#[derive(Debug, Default, PartialEq)]
pub struct Parsed {
    pub records: Vec<(LogLevel, String)>,
    pub lines: Vec<String>,
}

impl Parser {
    /// Take the next bytes read. Every line comes back at once, but the newest
    /// record waits for its next line, [`Parser::flush`] or [`Parser::finish`].
    pub fn feed(&mut self, bytes: &[u8]) -> Parsed {
        self.partial.extend_from_slice(bytes);
        let Some(end) = self.partial.iter().rposition(|&b| b == b'\n') else {
            return Parsed::default();
        };
        let whole: Vec<u8> = self.partial.drain(..=end).collect();
        self.lines(&whole[..end])
    }

    /// Whether a record is held back, waiting to see if more of it comes.
    pub fn holding(&self) -> bool {
        self.held.is_some()
    }

    /// Nothing more came in time: let the held record go. A further line of it
    /// that arrives later becomes a record of its own, at its level.
    pub fn flush(&mut self) -> Parsed {
        Parsed { records: self.held.take().into_iter().collect(), lines: Vec::new() }
    }

    /// The pipe closed: whatever's left is a last line, and nothing is held.
    pub fn finish(&mut self) -> Parsed {
        let rest = std::mem::take(&mut self.partial);
        let mut read = if rest.is_empty() { Parsed::default() } else { self.lines(&rest) };
        read.records.extend(self.held.take());
        read
    }

    fn lines(&mut self, bytes: &[u8]) -> Parsed {
        let mut read = Parsed::default();
        for line in bytes.split(|&b| b == b'\n') {
            let line = String::from_utf8_lossy(line.strip_suffix(b"\r").unwrap_or(line)).into_owned();
            if let Some(rest) = line.strip_prefix('\t') {
                match &mut self.held {
                    Some((_, text)) => {
                        text.push('\n');
                        text.push_str(rest);
                    }
                    None => self.held = Some((self.last.unwrap_or(LogLevel::Print), rest.to_owned())),
                }
            } else {
                let (level, text) = level_of(&line);
                self.last = Some(level);
                read.records.extend(self.held.replace((level, text.to_owned())));
            }
            read.lines.push(line);
        }
        read
    }
}

/// A line's level and text: app-host's `LEVEL message`, or else `print`.
fn level_of(line: &str) -> (LogLevel, &str) {
    const LEVELS: [(&str, LogLevel); 5] = [
        ("ERROR ", LogLevel::Error),
        ("WARN ", LogLevel::Warn),
        ("INFO ", LogLevel::Info),
        ("DEBUG ", LogLevel::Debug),
        ("TRACE ", LogLevel::Trace),
    ];
    LEVELS
        .iter()
        .find_map(|(prefix, level)| line.strip_prefix(prefix).map(|text| (*level, text)))
        .unwrap_or((LogLevel::Print, line))
}

/// Read app `app`'s output from `pipe` on a thread of its own, until every
/// writer has closed it.
pub fn spawn_reader(app: String, pipe: io::PipeReader, store: Shared) -> io::Result<()> {
    std::thread::Builder::new().name(format!("log {app}")).spawn(move || read(&app, pipe, &store)).map(|_| ())
}

/// Never panics and never stops reading early: a full pipe would block the app.
fn read(app: &str, mut pipe: io::PipeReader, store: &Shared) {
    let mut parser = Parser::default();
    let mut buf = [0u8; 8192];
    loop {
        if parser.holding() && !readable(&pipe, HOLD) {
            keep(app, store, parser.flush());
        }
        let n = match pipe.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        keep(app, store, parser.feed(&buf[..n]));
    }
    keep(app, store, parser.finish());
}

/// Whether `pipe` has something to read (or has closed) within `wait`. An error
/// says yes, so the read that follows reports it.
fn readable(pipe: &io::PipeReader, wait: std::time::Duration) -> bool {
    let mut fd = libc::pollfd { fd: pipe.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    let ms = wait.as_millis().try_into().unwrap_or(libc::c_int::MAX);
    // SAFETY: poll(2) on one pollfd we own, for the length of the call.
    unsafe { libc::poll(&mut fd, 1, ms) != 0 }
}

fn keep(app: &str, store: &Shared, read: Parsed) {
    if !read.lines.is_empty() {
        // One lock for the read's lines, so they stay together in the system log.
        let mut err = io::stderr().lock();
        for line in &read.lines {
            let _ = err.write_all(format!("{app}: {line}\n").as_bytes());
        }
    }
    if !read.records.is_empty() {
        let at_ms = now_ms();
        let mut store = lock(store);
        for (level, text) in read.records {
            store.push(app, level, text, at_ms);
        }
    }
}

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Whether `from` may read `app`'s logs; `inspects` says whether an app holds
/// `inspect_logs`.
fn allowed(from: Option<&Sender>, app: &str, inspects: &dyn Fn(&str) -> bool) -> Result<(), BusError> {
    match from {
        Some(Sender::Service(_) | Sender::Conn(_)) => Ok(()),
        Some(Sender::App { app: caller, .. }) if caller == app || inspects(caller) => Ok(()),
        Some(Sender::App { app: caller, .. }) => Err(BusError {
            code: code::PERMISSION_DENIED.into(),
            message: format!("{caller} needs the inspect_logs capability to read {app}'s logs"),
        }),
        None => Err(BusError { code: code::PERMISSION_DENIED.into(), message: "who's asking?".into() }),
    }
}

/// What to send for a `logs` request.
#[derive(Debug, PartialEq)]
pub enum Answer {
    /// The whole answer.
    Respond(Result<Value, BusError>),
    /// The stream's first part; it stays open.
    Part(Value),
}

/// What the main loop sends for the open streams.
#[derive(Debug, PartialEq)]
pub enum Out {
    Part(u64, Value),
    /// The caller may no longer read the app's logs (its grant was revoked).
    End(u64, BusError),
}

/// The open `logs` streams.
#[derive(Default)]
pub struct Followers {
    list: Vec<Follower>,
}

struct Follower {
    id: u64,
    from: Option<Sender>,
    app: String,
    /// The number of the next record to send.
    next: u64,
}

impl Followers {
    /// Answer request `id`, a `logs` request from `from`.
    pub fn request(
        &mut self,
        store: &Store,
        id: u64,
        from: Option<&Sender>,
        params: Value,
        stream: bool,
        inspects: &dyn Fn(&str) -> bool,
    ) -> Answer {
        let refuse =
            |code: &str, message: String| Answer::Respond(Err(BusError { code: code.into(), message }));
        let app = match serde_json::from_value::<LogsParams>(params) {
            Ok(LogsParams { app }) if super::valid_app_id(&app) => app,
            Ok(LogsParams { app }) => return refuse(code::BAD_REQUEST, format!("{app:?} is not an app id")),
            Err(_) => return refuse(code::BAD_REQUEST, "logs takes {\"app\": \"<app id>\"}".into()),
        };
        if let Err(e) = allowed(from, &app, inspects) {
            return Answer::Respond(Err(e));
        }
        let result = to_value(store.since(&app, 0));
        if !stream {
            return Answer::Respond(Ok(result));
        }
        if self.list.len() >= MAX_FOLLOWERS {
            return refuse(code::LIMIT_EXCEEDED, format!("at most {MAX_FOLLOWERS} logs streams at once"));
        }
        self.list.push(Follower { id, from: from.cloned(), app: app.clone(), next: store.next_seq(&app) });
        Answer::Part(result)
    }

    /// What arrived for each stream since the last poll, and the streams that
    /// end because their caller may no longer read.
    pub fn poll(&mut self, store: &Store, inspects: &dyn Fn(&str) -> bool) -> Vec<Out> {
        let mut out = Vec::new();
        self.list.retain_mut(|f| {
            if let Err(e) = allowed(f.from.as_ref(), &f.app, inspects) {
                out.push(Out::End(f.id, e));
                return false;
            }
            let records = store.since(&f.app, f.next);
            if let Some(last) = records.last() {
                f.next = last.seq + 1;
                out.push(Out::Part(f.id, to_value(records)));
            }
            true
        });
        out
    }

    pub fn cancelled(&mut self, id: u64) {
        self.list.retain(|f| f.id != id);
    }

    /// The broker went, and every stream with it.
    pub fn clear(&mut self) {
        self.list.clear();
    }
}

fn to_value(records: Vec<LogRecord>) -> Value {
    serde_json::to_value(LogsResult { records }).expect("serializes")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn records(read: &Parsed) -> Vec<(LogLevel, &str)> {
        read.records.iter().map(|(l, t)| (*l, t.as_str())).collect()
    }

    /// Feed `bytes` and let the held record go, as the reader does once nothing
    /// more comes.
    fn feed_all(p: &mut Parser, bytes: &[u8]) -> Parsed {
        let mut read = p.feed(bytes);
        read.records.extend(p.flush().records);
        read
    }

    #[test]
    fn reads_app_host_records_and_other_lines() {
        let mut p = Parser::default();
        let read = feed_all(&mut p, b"INFO app-host: running x\nWARN low\nthread 'main' panicked\n");
        assert_eq!(
            records(&read),
            [
                (LogLevel::Info, "app-host: running x"),
                (LogLevel::Warn, "low"),
                (LogLevel::Print, "thread 'main' panicked")
            ]
        );
        assert_eq!(read.lines, ["INFO app-host: running x", "WARN low", "thread 'main' panicked"]);
    }

    #[test]
    fn a_stack_trace_stays_one_record() {
        let mut p = Parser::default();
        let read = feed_all(
            &mut p,
            b"ERROR TypeError: no\n\t    at f (app.js:3)\n\t    at g (app.js:9)\nINFO next\n",
        );
        assert_eq!(
            records(&read),
            [
                (LogLevel::Error, "TypeError: no\n    at f (app.js:3)\n    at g (app.js:9)"),
                (LogLevel::Info, "next")
            ]
        );
    }

    #[test]
    fn a_line_split_across_reads_waits_for_its_newline() {
        let mut p = Parser::default();
        assert_eq!(p.feed(b"INFO hel"), Parsed::default());
        let read = p.feed(b"lo\nINFO wo");
        assert_eq!(read.lines, ["INFO hello"], "lines go to the system log at once");
        assert!(read.records.is_empty() && p.holding(), "the record waits for more of it");
        assert_eq!(
            records(&p.finish()),
            [(LogLevel::Info, "hello"), (LogLevel::Info, "wo")],
            "the held record, then the last line without its newline"
        );
        assert!(!p.holding());
        assert_eq!(p.finish(), Parsed::default());
    }

    #[test]
    fn a_further_line_in_a_later_read_joins_its_record() {
        let mut p = Parser::default();
        let first = p.feed(b"ERROR TypeError: boom\n");
        assert!(first.records.is_empty() && p.holding());
        let second = p.feed(b"\t    at f (app.js:3)\n");
        assert_eq!(second.lines, ["\t    at f (app.js:3)"]);
        assert!(second.records.is_empty(), "still held: more of it may come");
        assert_eq!(
            records(&p.feed(b"INFO next\n")),
            [(LogLevel::Error, "TypeError: boom\n    at f (app.js:3)")]
        );
        assert_eq!(records(&p.flush()), [(LogLevel::Info, "next")]);
        assert_eq!(p.flush(), Parsed::default());
    }

    #[test]
    fn a_further_line_after_its_record_was_let_go_keeps_its_level() {
        let mut p = Parser::default();
        assert_eq!(records(&feed_all(&mut p, b"ERROR boom\n")), [(LogLevel::Error, "boom")]);
        assert_eq!(records(&feed_all(&mut p, b"\tat f\n")), [(LogLevel::Error, "at f")]);
    }

    #[test]
    fn the_reader_joins_a_further_line_written_apart_and_keeps_an_idle_record() {
        use std::time::Duration;
        let (pipe, mut w) = io::pipe().unwrap();
        let store = Shared::default();
        let reader = {
            let store = store.clone();
            std::thread::spawn(move || read("a.b", pipe, &store))
        };
        let texts = || lock(&store).since("a.b", 0).into_iter().map(|r| r.text).collect::<Vec<_>>();
        // Two writes, as a shell's printf makes, well inside HOLD of each other.
        w.write_all(b"ERROR TypeError: boom\n").unwrap();
        std::thread::sleep(Duration::from_millis(5));
        w.write_all(b"\t    at f (app.js:3)\n").unwrap();
        // Then quiet: the record is kept without waiting for another line.
        std::thread::sleep(HOLD * 4);
        assert_eq!(texts(), ["TypeError: boom\n    at f (app.js:3)"]);
        w.write_all(b"INFO last").unwrap();
        drop(w);
        reader.join().unwrap();
        assert_eq!(texts(), ["TypeError: boom\n    at f (app.js:3)", "last"]);
    }

    #[test]
    fn bad_utf8_and_carriage_returns_are_tidied() {
        let mut p = Parser::default();
        assert_eq!(records(&feed_all(&mut p, b"INFO a\xffb\r\n")), [(LogLevel::Info, "a\u{fffd}b")]);
    }

    #[test]
    fn keeps_the_newest_records_numbered() {
        let mut s = Store::default();
        for i in 0..MAX_LOG_RECORDS + 5 {
            s.push("a.b", LogLevel::Info, format!("{i}"), 7);
        }
        let all = s.since("a.b", 0);
        assert_eq!(all.len(), MAX_LOG_RECORDS);
        assert_eq!(all[0].seq, 5);
        assert_eq!(all[0].text, "5");
        assert_eq!(s.next_seq("a.b"), MAX_LOG_RECORDS as u64 + 5);
        assert_eq!(s.since("a.b", MAX_LOG_RECORDS as u64 + 3).len(), 2);
        assert!(s.since("c.d", 0).is_empty());
    }

    #[test]
    fn keeps_at_most_max_bytes_and_cuts_long_records() {
        let mut s = Store::default();
        let long = "é".repeat(MAX_LOG_RECORD_BYTES);
        s.push("a.b", LogLevel::Info, long, 0);
        let cut = &s.since("a.b", 0)[0].text;
        assert!(cut.len() <= MAX_LOG_RECORD_BYTES && cut.ends_with('…'));
        for _ in 0..MAX_LOG_BYTES / MAX_LOG_RECORD_BYTES + 3 {
            s.push("a.b", LogLevel::Info, "x".repeat(MAX_LOG_RECORD_BYTES), 0);
        }
        let total: usize = s.since("a.b", 0).iter().map(|r| r.text.len()).sum();
        assert!(total <= MAX_LOG_BYTES);
    }

    fn app(id: &str) -> Sender {
        Sender::App { app: id.into(), conn: 9 }
    }

    const NOBODY: &dyn Fn(&str) -> bool = &|_| false;
    const INSPECTOR: &dyn Fn(&str) -> bool = &|a| a == "org.moxon-os.inspector";

    fn denied(a: &Answer) -> bool {
        matches!(a, Answer::Respond(Err(e)) if e.code == code::PERMISSION_DENIED)
    }

    #[test]
    fn who_may_read_whose_logs() {
        let mut s = Store::default();
        s.push("org.x.notes", LogLevel::Info, "hi".into(), 1);
        let mut f = Followers::default();
        let params = || json!({"app": "org.x.notes"});
        let ask = |f: &mut Followers, from: Option<&Sender>, inspects| {
            f.request(&s, 1, from, params(), false, inspects)
        };
        assert!(denied(&ask(&mut f, Some(&app("org.x.mail")), NOBODY)), "another app");
        assert!(denied(&ask(&mut f, None, NOBODY)));
        assert!(!denied(&ask(&mut f, Some(&app("org.x.notes")), NOBODY)), "its own");
        assert!(!denied(&ask(&mut f, Some(&app("org.moxon-os.inspector")), INSPECTOR)));
        assert!(!denied(&ask(&mut f, Some(&Sender::Conn(3)), NOBODY)), "a tool");
        let Answer::Respond(Ok(v)) = ask(&mut f, Some(&Sender::Service("x".into())), NOBODY) else {
            panic!()
        };
        assert_eq!(v["records"][0]["text"], "hi");
        assert_eq!(v["records"][0]["level"], "info");
    }

    #[test]
    fn refuses_what_isnt_an_app_id() {
        let s = Store::default();
        let mut f = Followers::default();
        for params in [json!({"app": "../etc"}), json!({}), json!(null)] {
            let a = f.request(&s, 1, Some(&Sender::Conn(1)), params, false, NOBODY);
            assert!(matches!(a, Answer::Respond(Err(e)) if e.code == code::BAD_REQUEST));
        }
    }

    #[test]
    fn a_stream_sends_what_was_kept_then_what_arrives() {
        let mut s = Store::default();
        s.push("a.b", LogLevel::Info, "old".into(), 1);
        let mut f = Followers::default();
        let Answer::Part(first) =
            f.request(&s, 4, Some(&Sender::Conn(1)), json!({"app": "a.b"}), true, NOBODY)
        else {
            panic!("a stream")
        };
        assert_eq!(first["records"][0]["text"], "old");
        assert!(f.poll(&s, NOBODY).is_empty(), "nothing new");
        s.push("a.b", LogLevel::Warn, "new".into(), 2);
        s.push("c.d", LogLevel::Warn, "other app".into(), 2);
        let out = f.poll(&s, NOBODY);
        let [Out::Part(4, v)] = out.as_slice() else { panic!("{out:?}") };
        assert_eq!(v["records"].as_array().unwrap().len(), 1);
        assert_eq!(v["records"][0]["text"], "new");
        assert!(f.poll(&s, NOBODY).is_empty(), "sent once");
        f.cancelled(4);
        s.push("a.b", LogLevel::Info, "later".into(), 3);
        assert!(f.poll(&s, NOBODY).is_empty(), "cancelled");
    }

    #[test]
    fn a_stream_ends_when_its_grant_goes() {
        let s = Store::default();
        let mut f = Followers::default();
        let inspector = app("org.moxon-os.inspector");
        let a = f.request(&s, 2, Some(&inspector), json!({"app": "a.b"}), true, INSPECTOR);
        assert!(matches!(a, Answer::Part(_)));
        let out = f.poll(&s, NOBODY);
        assert!(matches!(out.as_slice(), [Out::End(2, e)] if e.code == code::PERMISSION_DENIED));
        assert!(f.poll(&s, INSPECTOR).is_empty(), "gone");
    }

    #[test]
    fn streams_are_limited() {
        let s = Store::default();
        let mut f = Followers::default();
        for id in 0..MAX_FOLLOWERS as u64 {
            assert!(matches!(
                f.request(&s, id, Some(&Sender::Conn(1)), json!({"app": "a.b"}), true, NOBODY),
                Answer::Part(_)
            ));
        }
        let a = f.request(&s, 99, Some(&Sender::Conn(1)), json!({"app": "a.b"}), true, NOBODY);
        assert!(matches!(a, Answer::Respond(Err(e)) if e.code == code::LIMIT_EXCEEDED));
    }
}
