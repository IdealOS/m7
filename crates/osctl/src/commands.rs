//! The `osctl bus` subcommands, written against a connected client and an output
//! stream so tests can run them against an in-process broker.

use std::io::Write;
use std::path::Path;
use std::time::Duration;

use bus_client::{CallError, Client, Incoming, ListResult, Publication};
use protocol::Message;
use protocol::broker::TapEvent;
use protocol::bus::{Sender, TAP_TOPIC, code};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Debug, PartialEq)]
pub enum Command {
    List,
    Health,
    Hello,
    Call {
        to: String,
        method: String,
        params: Value,
        timeout: Option<Duration>,
    },
    /// A streamed request: print each part as a JSON line, stopping after `count`
    /// parts if given.
    Stream {
        to: String,
        method: String,
        params: Value,
        count: Option<u64>,
    },
    Pub {
        topic: String,
        data: Value,
    },
    Sub {
        pattern: String,
    },
    Tap,
    Echo {
        name: String,
    },
    Bench {
        seconds: u64,
        size: usize,
    },
    /// Store a file as a blob and print what the db service says about it.
    /// A PNG of the screen, or of an app's window, from the compositor.
    Screenshot {
        out: std::path::PathBuf,
        app: Option<String>,
        /// Drawn again offscreen, not read back from the display.
        drawn: bool,
    },
    PutBlob {
        file: std::path::PathBuf,
    },
    /// `trim` (params as [`protocol::db::TrimParams`] takes them, but `after`),
    /// a batch at a time until it has looked at every document of the type:
    /// a line of progress for each, then the totals as JSON.
    DbTrim {
        params: Value,
    },
    /// Build if needed, install and launch the app in `dir`; with `watch`, again on every change.
    AppInstall {
        dir: std::path::PathBuf,
        watch: bool,
    },
    AppList,
    /// Print a style sheet's edits (`builtin`: the built-in system sheet).
    StyleGet {
        target: String,
    },
    /// Check a style sheet, and with a target, set that sheet's edits to it.
    StyleSet {
        target: Option<String>,
        file: String,
    },
    /// `launch` or `stop` an app through session.
    AppControl {
        method: &'static str,
        id: String,
    },
    /// Show a document in the app that opens its type, through session.
    AppOpen {
        doc: String,
    },
    /// Say what removing an installed app would take away; with `yes`, stop it
    /// and remove it.
    AppUninstall {
        id: String,
        yes: bool,
    },
    /// Print what an app printed, as session kept it; with `follow`, then what
    /// it prints next, until interrupted.
    AppLogs {
        id: String,
        follow: bool,
    },
    /// Write a blob to a file, or standard output.
    GetBlob {
        hash: String,
        out: Option<std::path::PathBuf>,
    },
    /// Print the battery.
    Battery,
    /// Drive importd.
    Import(crate::import::Import),
    /// Drive jellyfind.
    Jellyfin(crate::jellyfin::Jellyfin),
    Passwords(crate::passwords::Passwords),
    Pdf(crate::pdf::Pdf),
    Print(crate::print::Print),
    Audio(crate::audio::Audio),
    Bluetooth(crate::bluetooth::Bluetooth),
    Inspect(crate::inspect::Inspect),
    Mail(crate::mail::Mail),
}

/// How long one batch of `trim` may take. A batch is a few seconds even on a Pi.
const TRIM_BATCH_TIMEOUT: Duration = Duration::from_secs(5 * 60);

async fn trim(bus: &Client, mut params: Value, out: &mut impl Write) -> Result<(), String> {
    use protocol::db::{SERVICE, TrimResult, method};
    let w = |e: std::io::Error| e.to_string();
    let mb = |b: u64| b as f64 / 1e6;
    let mut total = TrimResult { looked_at: 0, trimmed: 0, bytes_before: 0, bytes_after: 0, next: None };
    loop {
        let answer = bus
            .request_timeout(SERVICE, method::TRIM, params.clone(), TRIM_BATCH_TIMEOUT)
            .await
            .map_err(|e| e.to_string())?;
        let t: TrimResult = serde_json::from_value(answer).map_err(|e| format!("db answered oddly: {e}"))?;
        total.looked_at += t.looked_at;
        total.trimmed += t.trimmed;
        total.bytes_before += t.bytes_before;
        total.bytes_after += t.bytes_after;
        writeln!(
            out,
            "looked at {}, trimmed {}: {:.1} MB to {:.1} MB",
            total.looked_at,
            total.trimmed,
            mb(total.bytes_before),
            mb(total.bytes_after)
        )
        .map_err(w)?;
        out.flush().map_err(w)?;
        match t.next {
            Some(next) => params["after"] = json!(next),
            None => break,
        }
    }
    writeln!(out, "{}", json!(total)).map_err(w)
}

/// How long a service gets to answer `health`: one that is well answers in
/// milliseconds, since its bus connection answers for it.
const HEALTH_WAIT: Duration = Duration::from_secs(2);

/// From this long with requests waiting and none taken, a service is behind.
const BEHIND_MS: u64 = 1000;

/// `bus health`: ask every service on the bus how it is ([`protocol::health`]),
/// all at once, and say it as a table: one line a service, in name order.
async fn health(bus: &Client, out: &mut impl Write) -> Result<(), String> {
    let list = bus.list().await.map_err(|e| e.to_string())?;
    let asked: Vec<_> = list
        .services
        .keys()
        .map(|name| {
            let (bus, name) = (bus.clone(), name.clone());
            tokio::spawn(async move {
                bus.request_timeout(&name, protocol::health::METHOD, Value::Null, HEALTH_WAIT).await
            })
        })
        .collect();
    let mut rows = vec![["SERVICE", "PROGRAM", "BUILD", "UP", "MEMORY", "STATE"].map(String::from)];
    let mut unwell = 0;
    for (name, answer) in list.services.keys().zip(asked) {
        let answer = answer.await.map_err(|e| e.to_string())?;
        let row = match answer.map(serde_json::from_value::<protocol::health::Health>) {
            Ok(Ok(h)) => {
                let state = if h.waiting > 0 && h.waiting_ms >= BEHIND_MS {
                    unwell += 1;
                    format!("behind: {} waiting, none taken for {}", h.waiting, span(h.waiting_ms))
                } else {
                    "ok".to_owned()
                };
                let memory = h.rss_kb.map(|kb| format!("{} MB", kb / 1024)).unwrap_or_else(|| "-".into());
                [
                    name.clone(),
                    h.program,
                    format!("{} {}", h.version, h.commit),
                    span(h.uptime_ms),
                    memory,
                    state,
                ]
            }
            // Not a service on the shared base: it took the request for one of its own.
            Ok(Err(_)) => unanswered(name, "no health answer"),
            Err(CallError::Bus(e)) if e.code == code::TIMEOUT => {
                unwell += 1;
                unanswered(
                    name,
                    &format!(
                        "no answer in {}: stuck, or busy outright",
                        span(HEALTH_WAIT.as_millis() as u64)
                    ),
                )
            }
            Err(_) => unanswered(name, "no health answer"),
        };
        rows.push(row);
    }
    let w = |e: std::io::Error| e.to_string();
    let widths: Vec<usize> =
        (0..5).map(|c| rows.iter().map(|r| r[c].chars().count()).max().unwrap_or(0)).collect();
    for row in &rows {
        for (cell, width) in row.iter().zip(&widths) {
            write!(out, "{cell:<width$}  ").map_err(w)?;
        }
        writeln!(out, "{}", row[5]).map_err(w)?;
    }
    let services = rows.len() - 1;
    match unwell {
        0 => writeln!(out, "{services} service(s), none stuck or behind").map_err(w),
        n => writeln!(out, "{services} service(s), {n} stuck or behind").map_err(w),
    }
}

/// A row for a service that gave no health answer, and why.
fn unanswered(name: &str, why: &str) -> [String; 6] {
    [name.to_owned(), "-".into(), "-".into(), "-".into(), "-".into(), why.to_owned()]
}

/// A time in ms as a person says it: `850 ms`, `12 s`, `7 min`, `3 h`, `2 d`.
fn span(ms: u64) -> String {
    match ms {
        0..1000 => format!("{ms} ms"),
        1000..120_000 => format!("{} s", ms / 1000),
        120_000..7_200_000 => format!("{} min", ms / 60_000),
        7_200_000..172_800_000 => format!("{} h", ms / 3_600_000),
        _ => format!("{} d", ms / 86_400_000),
    }
}

/// `path` is the broker's socket, for commands that open a second connection.
pub async fn run(bus: &Client, path: &Path, command: Command, out: &mut impl Write) -> Result<(), String> {
    let w = |e: std::io::Error| e.to_string();
    match command {
        Command::List => {
            let list = bus.list().await.map_err(|e| e.to_string())?;
            write_list(&list, out).map_err(w)
        }
        Command::Health => health(bus, out).await,
        Command::Battery => crate::battery::run(bus, out).await,
        Command::Import(what) => crate::import::run(bus, what, out).await,
        Command::Jellyfin(what) => crate::jellyfin::run(bus, what, out).await,
        Command::Passwords(what) => crate::passwords::run(bus, what, out).await,
        Command::Pdf(what) => crate::pdf::run(bus, what, out).await,
        Command::Print(what) => crate::print::run(bus, what, out).await,
        Command::Audio(what) => crate::audio::run(bus, what, out).await,
        Command::Bluetooth(what) => crate::bluetooth::run(bus, what, out).await,
        Command::Inspect(what) => crate::inspect::run(bus, what, out).await,
        Command::Mail(what) => crate::mail::run(bus, what, out).await,
        Command::Hello => {
            let hello = bus.hello().await.map_err(|e| e.to_string())?;
            writeln!(out, "{}", json!(hello)).map_err(w)
        }
        Command::Call { to, method, params, timeout } => {
            let answer = match timeout {
                Some(t) => bus.request_timeout(&to, &method, params, t).await,
                None => bus.request(&to, &method, params).await,
            };
            let answer = answer.map_err(|e| e.to_string())?;
            writeln!(out, "{answer}").map_err(w)
        }
        Command::Stream { to, method, params, count } => {
            let mut stream = bus.request_stream(&to, &method, params).await.map_err(|e| e.to_string())?;
            let mut printed = 0;
            while count.is_none_or(|n| printed < n) {
                match stream.next().await {
                    Some(Ok(part)) => {
                        writeln!(out, "{part}").map_err(w)?;
                        out.flush().map_err(w)?;
                        printed += 1;
                    }
                    Some(Err(e)) => return Err(e.to_string()),
                    None => break,
                }
            }
            Ok(())
        }
        Command::Pub { topic, data } => {
            bus.publish(&topic, data).await.map_err(|e| e.to_string())?;
            // Publishing has no answer; a round trip makes sure the broker has read
            // the publish before this process exits and closes the connection.
            bus.hello().await.map(drop).map_err(|e| e.to_string())
        }
        Command::Sub { pattern } => {
            let mut sub = bus.subscribe(&pattern).await.map_err(|e| e.to_string())?;
            while let Some(p) = sub.next().await {
                // Stdout is line-buffered, so each line shows up as it's written.
                writeln!(out, "{}", json!({"topic": p.topic, "from": p.from, "data": p.data})).map_err(w)?;
            }
            Err("the bus closed the connection".into())
        }
        Command::Tap => {
            let mut tap = bus.subscribe(TAP_TOPIC).await.map_err(|e| e.to_string())?;
            while let Some(p) = tap.next().await {
                writeln!(out, "{}", tap_line(&p)).map_err(w)?;
            }
            Err("the bus closed the connection".into())
        }
        Command::Echo { name } => {
            bus.claim(&name).await.map_err(|e| e.to_string())?;
            writeln!(out, "serving {name}").map_err(w)?;
            out.flush().map_err(w)?;
            echo(bus).await;
            Err("the bus closed the connection".into())
        }
        Command::AppInstall { dir, watch } => crate::apps::install(bus, &dir, watch, out).await,
        Command::AppList => crate::apps::list(bus, out).await,
        Command::StyleGet { target } => crate::style::get(bus, &target, out).await,
        Command::StyleSet { target, file } => {
            let css = if file.is_empty() { String::new() } else { crate::style::read(&file)? };
            match target {
                Some(t) => crate::style::set(bus, &t, &css, out).await,
                None => {
                    let mistakes = crate::style::check(bus, &css).await?;
                    if mistakes.is_empty() {
                        writeln!(out, "no mistakes").map_err(w)
                    } else {
                        Err(mistakes.join("\n"))
                    }
                }
            }
        }
        Command::AppControl { method, id } => crate::apps::control(bus, method, &id).await,
        Command::AppUninstall { id, yes } => crate::apps::uninstall(bus, &id, yes, out).await,
        Command::AppLogs { id, follow } => crate::apps::logs(bus, &id, follow, out).await,
        Command::AppOpen { doc } => {
            let app = crate::apps::open(bus, &doc).await?;
            writeln!(out, "opened in {app}").map_err(w)
        }
        Command::Screenshot { out: path, app, drawn } => {
            let f = std::fs::File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let params =
                serde_json::to_value(protocol::scene::ScreenshotParams { app, drawn }).expect("serializes");
            let reply = bus
                .request_with(
                    protocol::scene::SERVICE,
                    protocol::scene::method::SCREENSHOT,
                    params,
                    vec![f.into()],
                    Some(std::time::Duration::from_secs(30)),
                )
                .await;
            match reply {
                Ok(r) => writeln!(out, "{} ({}x{})", path.display(), r.result["width"], r.result["height"])
                    .map_err(w),
                Err(e) => {
                    let _ = std::fs::remove_file(&path);
                    Err(e.to_string())
                }
            }
        }
        Command::DbTrim { params } => trim(bus, params, out).await,
        Command::PutBlob { file } => {
            let f = std::fs::File::open(&file).map_err(|e| format!("{}: {e}", file.display()))?;
            let reply = bus
                .request_with(
                    protocol::db::SERVICE,
                    protocol::db::method::PUT_BLOB,
                    Value::Null,
                    vec![f.into()],
                    None,
                )
                .await
                .map_err(|e| e.to_string())?;
            writeln!(out, "{}", reply.result).map_err(w)
        }
        Command::GetBlob { hash, out: to } => {
            let reply = bus
                .request_with(
                    protocol::db::SERVICE,
                    protocol::db::method::GET_BLOB,
                    json!({"hash": hash}),
                    Vec::new(),
                    None,
                )
                .await
                .map_err(|e| e.to_string())?;
            let Some(fd) = reply.fds.into_iter().next() else {
                return Err("the db service sent no descriptor".into());
            };
            let mut blob = std::fs::File::from(fd);
            match to {
                Some(path) => {
                    let mut f =
                        std::fs::File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                    std::io::copy(&mut blob, &mut f).map_err(w)?;
                    Ok(())
                }
                None => std::io::copy(&mut blob, out).map(drop).map_err(w),
            }
        }
        Command::Bench { seconds, size } => {
            let service = Client::connect(path).await.map_err(|e| e.to_string())?;
            let report = crate::bench::run(bus, service, Duration::from_secs(seconds), size).await?;
            write!(out, "{report}").map_err(w)
        }
    }
}

/// Answer every request with its params, until the connection closes.
pub async fn echo(bus: &Client) {
    let Some(mut requests) = bus.take_requests() else { return };
    while let Some(incoming) = requests.next().await {
        if let Incoming::Request { id, params, .. } = incoming
            && bus.respond(id, Ok(params)).await.is_err()
        {
            return;
        }
    }
}

fn write_list(list: &ListResult, out: &mut impl Write) -> std::io::Result<()> {
    // A BTreeMap, so already sorted by name.
    for (name, conn) in &list.services {
        writeln!(out, "{name:<16} connection {conn}")?;
    }
    writeln!(out, "{} connection(s)", list.connections)
}

/// One line per traced message: who sent it, then what it was.
pub fn tap_line(p: &Publication) -> String {
    let Ok(TapEvent { conn, sender, msg, bus_id }) = TapEvent::deserialize(&p.data) else {
        return format!("? {}", p.data);
    };
    let who = match sender {
        Sender::Service(name) => name,
        Sender::App { app, .. } => format!("app {app}"),
        Sender::Conn(_) => "conn".to_owned(),
    };
    let who = format!("{who}#{conn}");
    let compact = |v: &Value| if v.is_null() { String::new() } else { format!(" {v}") };
    match msg {
        Message::Request { id, to, method, params, stream, .. } => {
            let stream = if stream { " (streamed)" } else { "" };
            let routed = bus_id.map(|id| format!(" (bus id {id})")).unwrap_or_default();
            format!("{who} request {id} -> {to}.{method}{}{stream}{routed}", compact(&params))
        }
        Message::Response { id, ok: true, result, .. } => {
            format!("{who} response {id} ok{}", compact(&result.unwrap_or_default()))
        }
        Message::Response { id, error, .. } => match error {
            Some(e) => format!("{who} response {id} error {}: {}", e.code, e.message),
            None => format!("{who} response {id} error"),
        },
        Message::Publish { topic, data, .. } => format!("{who} publish {topic}{}", compact(&data)),
        Message::Subscribe { topic, .. } => format!("{who} subscribe {topic}"),
        Message::Unsubscribe { topic, .. } => format!("{who} unsubscribe {topic}"),
        Message::Stream { id, data, .. } => format!("{who} stream {id}{}", compact(&data)),
        Message::Cancel { id } => format!("{who} cancel {id}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use tokio::net::UnixListener;

    struct Bus {
        path: PathBuf,
        dir: PathBuf,
    }

    impl Bus {
        fn start(name: &str) -> Bus {
            let dir = std::env::temp_dir().join(format!("osctl-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("bus.sock");
            tokio::spawn(busd::serve(UnixListener::bind(&path).unwrap(), Box::new(busd::AllowAll), None));
            Bus { path, dir }
        }

        async fn client(&self) -> Client {
            Client::connect(&self.path).await.unwrap()
        }
    }

    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    async fn output(bus: &Client, command: Command) -> Result<String, String> {
        let mut out = Vec::new();
        run(bus, Path::new("/nonexistent"), command, &mut out).await?;
        Ok(String::from_utf8(out).unwrap())
    }

    #[tokio::test]
    async fn call_list_and_echo() {
        let bus = Bus::start("call");
        let server = bus.client().await;
        server.claim("echo").await.unwrap();
        tokio::spawn(async move { echo(&server).await });
        let me = bus.client().await;

        let call = Command::Call {
            to: "echo".into(),
            method: "ping".into(),
            params: json!({"n": 1}),
            timeout: None,
        };
        assert_eq!(output(&me, call).await.unwrap(), "{\"n\":1}\n");
        // echo isn't on the shared base, so it has no health answer of its own;
        // a service that said who it is has one.
        let well = bus.client().await;
        well.claim("well").await.unwrap();
        well.answer_health("welld");
        let health = output(&me, Command::Health).await.unwrap();
        let lines: Vec<&str> = health.lines().collect();
        assert!(lines[0].starts_with("SERVICE  PROGRAM  BUILD"), "{health}");
        assert!(lines[1].starts_with("echo ") && lines[1].ends_with("no health answer"), "{health}");
        assert!(
            lines[2].starts_with("well ") && lines[2].contains(" welld ") && lines[2].ends_with("ok"),
            "{health}"
        );
        assert_eq!(lines[3], "2 service(s), none stuck or behind");
        drop(well);
        tokio::time::sleep(Duration::from_millis(50)).await;

        let list = output(&me, Command::List).await.unwrap();
        assert!(list.starts_with("echo "), "{list}");
        assert!(list.ends_with("2 connection(s)\n"), "{list}");

        let call =
            Command::Call { to: "nobody".into(), method: "x".into(), params: Value::Null, timeout: None };
        let err = output(&me, call).await.unwrap_err();
        assert!(err.starts_with("no_such_service:"), "{err}");
    }

    #[tokio::test]
    async fn trim_goes_on_from_each_batch_until_there_are_no_more() {
        let bus = Bus::start("trim");
        let server = bus.client().await;
        server.claim(protocol::db::SERVICE).await.unwrap();
        let mut requests = server.take_requests().unwrap();
        let (seen_tx, mut seen) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Some(Incoming::Request { id, method, params, .. }) = requests.next().await {
                assert_eq!(method, "trim");
                let after = params["after"].as_i64().unwrap_or(0);
                seen_tx.send(params).unwrap();
                let next = if after < 20 { json!(after + 10) } else { Value::Null };
                let batch = json!({"looked_at": 10, "trimmed": 4, "bytes_before": 4_000_000, "bytes_after": 500_000, "next": next});
                server.respond(id, Ok(batch)).await.unwrap();
            }
        });
        let me = bus.client().await;
        let params = json!({"type": "Email", "unset": ["html"]});
        let text = output(&me, Command::DbTrim { params }).await.unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "looked at 10, trimmed 4: 4.0 MB to 0.5 MB");
        assert_eq!(lines[2], "looked at 30, trimmed 12: 12.0 MB to 1.5 MB");
        let total: Value = serde_json::from_str(lines[3]).unwrap();
        assert_eq!(
            total,
            json!({"looked_at": 30, "trimmed": 12, "bytes_before": 12_000_000, "bytes_after": 1_500_000})
        );
        let afters: Vec<Value> =
            std::iter::from_fn(|| seen.try_recv().ok()).map(|p| p["after"].clone()).collect();
        assert_eq!(afters, [Value::Null, json!(10), json!(20)]);
    }

    #[tokio::test]
    async fn stream_prints_each_part_and_stops_at_the_count() {
        let bus = Bus::start("stream");
        let server = bus.client().await;
        server.claim("counter").await.unwrap();
        let mut requests = server.take_requests().unwrap();
        tokio::spawn(async move {
            while let Some(Incoming::Request { id, params, .. }) = requests.next().await {
                for n in 0..params.as_u64().unwrap() {
                    server.stream(id, json!(n)).await.unwrap();
                }
                server.respond(id, Ok(Value::Null)).await.unwrap();
            }
        });
        let me = bus.client().await;
        let stream =
            |params, count| Command::Stream { to: "counter".into(), method: "count".into(), params, count };
        assert_eq!(output(&me, stream(json!(3), None)).await.unwrap(), "0\n1\n2\n");
        assert_eq!(output(&me, stream(json!(5), Some(2))).await.unwrap(), "0\n1\n");
        let err = output(
            &me,
            Command::Stream { to: "nobody".into(), method: "x".into(), params: Value::Null, count: None },
        );
        assert!(err.await.unwrap_err().starts_with("no_such_service:"));
    }

    #[tokio::test]
    async fn pub_reaches_a_subscriber() {
        let bus = Bus::start("pub");
        let listener = bus.client().await;
        let mut sub = listener.subscribe("news.*").await.unwrap();
        let me = bus.client().await;
        output(&me, Command::Pub { topic: "news.today".into(), data: json!("hi") }).await.unwrap();
        let p = sub.next().await.unwrap();
        assert_eq!((p.topic.as_str(), p.data), ("news.today", json!("hi")));
    }

    #[tokio::test]
    async fn bench_reports_numbers() {
        let bus = Bus::start("bench");
        let me = bus.client().await;
        let mut out = Vec::new();
        run(&me, &bus.path, Command::Bench { seconds: 1, size: 16 }, &mut out).await.unwrap();
        let text = String::from_utf8(out).unwrap();
        let last = text.lines().last().unwrap();
        assert!(last.starts_with("BENCH size=16 rtt_p50_us="), "{text}");
        let rps: f64 =
            last.split("requests_per_s=").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
        assert!(rps > 100.0, "{text}");
    }

    /// The broker closed the subscriber's connection: too much was sent at once.
    #[tokio::test]
    async fn bench_works_with_big_payloads() {
        let bus = Bus::start("bench-big");
        let me = bus.client().await;
        let mut out = Vec::new();
        run(&me, &bus.path, Command::Bench { seconds: 1, size: 65536 }, &mut out).await.unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("(one subscriber, 128 at a time)"), "{text}");
        assert!(text.lines().last().unwrap().starts_with("BENCH size=65536 "), "{text}");
    }

    #[test]
    fn tap_lines_read_as_who_did_what() {
        let line = |data: Value| {
            tap_line(&Publication { topic: TAP_TOPIC.into(), data, from: None, fds: Vec::new() })
        };
        assert_eq!(
            line(json!({"conn": 3, "sender": {"conn": 3}, "bus_id": 9,
                "msg": {"kind": "request", "id": 1, "to": "db", "method": "query", "params": {"a": 1}}})),
            r#"conn#3 request 1 -> db.query {"a":1} (bus id 9)"#
        );
        assert_eq!(
            line(
                json!({"conn": 2, "sender": {"service": "db"}, "msg": {"kind": "response", "id": 9, "ok": true, "result": []}})
            ),
            "db#2 response 9 ok []"
        );
        assert_eq!(
            line(json!({"conn": 4, "sender": {"app": {"app": "org.x", "conn": 4}},
                "msg": {"kind": "response", "id": 2, "ok": false, "error": {"code": "timeout", "message": "slow"}}})),
            "app org.x#4 response 2 error timeout: slow"
        );
        assert_eq!(
            line(
                json!({"conn": 2, "sender": {"service": "db"}, "msg": {"kind": "publish", "topic": "db.live.1", "data": null}})
            ),
            "db#2 publish db.live.1"
        );
        assert_eq!(line(json!({"not": "a tap event"})), r#"? {"not":"a tap event"}"#);
    }
}
