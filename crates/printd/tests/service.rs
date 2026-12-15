//! printd with dbd on a real broker, the real sandboxed `pdf-worker`, and a pretend
//! IPP printer on a loopback port: what it's sent, the queue, running out of paper,
//! cancelling, failing, and what apps may do.
//!
//! Needs `pdf-worker`, which `cargo test --workspace` (and `make test`) builds.

use std::fs::File;
use std::io::{BufRead, BufReader, Cursor, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bus_client::{CallError, Client, Incoming, Stream};
use busd::testing::TestBus;
use ipp::attribute::{IppAttribute, IppAttributes};
use ipp::model::{DelimiterTag, IppVersion, StatusCode};
use ipp::parser::IppParser;
use ipp::request::IppRequestResponse;
use ipp::value::IppValue;
use print::find::Advert;
use printd::Config;
use protocol::bus::code::{BAD_REQUEST, PERMISSION_DENIED};
use protocol::print::{
    PrintJob, PrintJobs, PrintSides, PrintState, PrinterDetails, PrintersResult, SERVICE, code,
};
use serde_json::{Value, json};

const PRINT_JOB: i16 = 0x02;
const CREATE_JOB: i16 = 0x05;
const SEND_DOCUMENT: i16 = 0x06;
const CANCEL_JOB: i16 = 0x08;
const GET_JOB: i16 = 0x09;

/// IPP's job states.
const PROCESSING: i32 = 5;
const CANCELLED: i32 = 7;
const ABORTED: i32 = 8;
const COMPLETED: i32 = 9;

/// How a pretend printer is, and what it was asked.
struct Laser {
    /// Whether it makes jobs before they're sent.
    makes_jobs: bool,
    /// Its `printer-state-reasons`.
    reasons: Vec<&'static str>,
    /// Out of paper: it stops reading a job partway until this is put back.
    stuck: bool,
    /// Doesn't take jobs.
    refuses: bool,
    /// What it says of every job, if it does.
    job_state: Option<i32>,
    /// Each operation, with its attributes and how many bytes of document came.
    asked: Vec<(i16, IppAttributes, usize)>,
}

type Shared = Arc<Mutex<Laser>>;

/// Start a printer: its address, and how it is.
fn laser(set: impl FnOnce(&mut Laser)) -> (String, Shared) {
    let mut laser = Laser {
        makes_jobs: true,
        reasons: vec!["none"],
        stuck: false,
        refuses: false,
        job_state: Some(COMPLETED),
        asked: Vec::new(),
    };
    set(&mut laser);
    let shared = Arc::new(Mutex::new(laser));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let uri = format!("ipp://127.0.0.1:{}/ipp/print", listener.local_addr().unwrap().port());
    let all = shared.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let laser = all.clone();
            std::thread::spawn(move || answer(stream.unwrap(), &laser));
        }
    });
    (uri, shared)
}

/// The rest of a chunked body, stopping while the printer is stuck.
struct Chunks<'a> {
    from: BufReader<TcpStream>,
    left: usize,
    laser: &'a Shared,
    read: usize,
    ended: bool,
}

impl Read for Chunks<'_> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if self.ended {
            return Ok(0);
        }
        // Past the attributes, so it's the document that's held up.
        while self.read > 4000 && self.laser.lock().unwrap().stuck {
            if self.laser.lock().unwrap().job_state == Some(CANCELLED) {
                return Err(std::io::Error::other("cancelled"));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut line = String::new();
        if self.left == 0 {
            self.from.read_line(&mut line)?;
            self.left = usize::from_str_radix(line.trim(), 16).map_err(std::io::Error::other)?;
            if self.left == 0 {
                self.ended = true;
                self.from.read_line(&mut line)?;
                return Ok(0);
            }
        }
        let most = out.len().min(self.left).min(4096);
        let n = self.from.read(&mut out[..most])?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        (self.left, self.read) = (self.left - n, self.read + n);
        if self.left == 0 {
            self.from.read_line(&mut line)?;
        }
        Ok(n)
    }
}

fn answer(mut to: TcpStream, laser: &Shared) -> std::io::Result<()> {
    let mut from = BufReader::new(to.try_clone()?);
    let (mut line, mut length) = (String::new(), None);
    loop {
        line.clear();
        from.read_line(&mut line)?;
        if line.trim().is_empty() {
            break;
        }
        if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = n.trim().parse::<usize>().ok();
        }
    }
    let mut body = Vec::new();
    match length {
        Some(n) => {
            body.resize(n, 0);
            from.read_exact(&mut body)?;
        }
        None => {
            Chunks { from, left: 0, laser, read: 0, ended: false }.read_to_end(&mut body)?;
        }
    }
    let (header, attributes, rest) = IppParser::new(Cursor::new(body)).parse_parts().unwrap();
    let mut document = Vec::new();
    rest.into_inner().read_to_end(&mut document)?;
    let operation = header.operation_or_status;
    let mut laser = laser.lock().unwrap();
    let status = match operation {
        PRINT_JOB | CREATE_JOB if laser.refuses => StatusCode::ServerErrorNotAcceptingJobs,
        _ => StatusCode::SuccessfulOk,
    };
    if operation == CANCEL_JOB {
        laser.job_state = Some(CANCELLED);
    }
    let mut reply = IppRequestResponse::new_response(IppVersion::v2_0(), status, header.request_id).unwrap();
    let mut add = |tag, name: &str, values: Vec<IppValue>| {
        reply.attributes_mut().add(tag, IppAttribute::with_name(name, IppValue::Array(values)).unwrap());
    };
    let words = |all: &[&str]| all.iter().map(|k| IppValue::new_keyword(*k).unwrap()).collect();
    let on = DelimiterTag::PrinterAttributes;
    match operation {
        PRINT_JOB | CREATE_JOB => add(DelimiterTag::JobAttributes, "job-id", vec![IppValue::Integer(42)]),
        GET_JOB => {
            let state = laser.job_state.map(IppValue::Enum);
            add(
                DelimiterTag::JobAttributes,
                if state.is_some() { "job-state" } else { "job-name" },
                match state {
                    Some(state) => vec![state],
                    None => vec![IppValue::Integer(0)],
                },
            );
        }
        SEND_DOCUMENT | CANCEL_JOB => {}
        _ => {
            let formats = [IppValue::new_mime_media_type("image/pwg-raster").unwrap()];
            add(on, "document-format-supported", formats.into());
            add(on, "pwg-raster-document-type-supported", words(&["sgray_8"]));
            add(on, "pwg-raster-document-resolution-supported", vec![IppValue::new_resolution(100, 100, 3)]);
            add(on, "media-default", words(&["na_letter_8.5x11in"]));
            add(
                on,
                "media-supported",
                words(&["na_letter_8.5x11in", "iso_a4_210x297mm", "custom_min_1x1in"]),
            );
            add(on, "media-ready", words(&["na_letter_8.5x11in"]));
            add(on, "sides-supported", words(&["one-sided", "two-sided-long-edge"]));
            add(on, "job-creation-attributes-supported", words(&["media", "sides", "copies"]));
            add(on, "copies-supported", vec![IppValue::RangeOfInteger { min: 1, max: 20 }]);
            add(on, "printer-state-reasons", words(&laser.reasons));
            add(on, "printer-state", vec![IppValue::Enum(if laser.stuck { 5 } else { 3 })]);
            let operations: &[i32] = if laser.makes_jobs { &[2, 5, 6, 8, 9, 11] } else { &[2, 8, 9, 11] };
            add(on, "operations-supported", operations.iter().map(|o| IppValue::Enum(*o)).collect());
        }
    }
    laser.asked.push((operation, attributes, document.len()));
    drop(laser);
    let reply = reply.to_bytes();
    write!(
        to,
        "HTTP/1.1 200 OK\r\nContent-Type: application/ipp\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        reply.len()
    )?;
    to.write_all(&reply)
}

fn asked(laser: &Shared) -> Vec<i16> {
    // How often it's looked at is a matter of time.
    let looks = [11, GET_JOB];
    laser.lock().unwrap().asked.iter().map(|a| a.0).filter(|o| !looks.contains(o)).collect()
}

fn advert(id: &str, uri: &str) -> Advert {
    Advert {
        name: format!("Laser {id}"),
        uri: uri.into(),
        uuid: Some(id.into()),
        model: None,
        place: None,
        formats: vec!["image/pwg-raster".into()],
        color: Some(false),
        duplex: Some(true),
    }
}

struct Setup {
    dir: PathBuf,
    bus: TestBus,
    tool: Client,
    perm: Client,
    doc: String,
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Setup {
    /// A broker, a stand-in permd, dbd with a three-page Document, and printd finding
    /// `printers`.
    async fn start(name: &str, printers: Vec<Advert>) -> Setup {
        let dir = std::env::temp_dir().join(format!("printd-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bus = TestBus::start(&dir.join("bus.sock"), Box::new(busd::AllowAll)).await;
        let perm = bus.system().await;
        perm.claim(protocol::perm::SERVICE).await.unwrap();
        let (mut requests, answers) = (perm.take_requests().unwrap(), perm.clone());
        tokio::spawn(async move {
            while let Some(Incoming::Request { id, .. }) = requests.next().await {
                let table = serde_json::to_value(protocol::perm::GrantsResult::default()).unwrap();
                let _ = answers.respond(id, Ok(table)).await;
            }
        });
        let db_bus = bus.system().await;
        db_bus.claim(protocol::db::SERVICE).await.unwrap();
        let db = dir.join("test.db");
        tokio::spawn(dbd::serve(db_bus, db::Store::open(&db).unwrap(), dbd::Config::beside(&db)));
        let print_bus = bus.system().await;
        print_bus.claim(SERVICE).await.unwrap();
        let worker = PathBuf::from(env!("CARGO_BIN_EXE_printd")).with_file_name("pdf-worker");
        assert!(worker.exists(), "pdf-worker is missing; run `cargo build --workspace` first");
        let config = Config {
            find: Arc::new(move || Ok(printers.clone())),
            look: Duration::from_millis(50),
            patience: Duration::from_millis(1500),
            ..Config::new(worker)
        };
        tokio::spawn(printd::serve(print_bus, config));

        let tool = bus.system().await;
        let path = dir.join("sample.pdf");
        std::fs::write(&path, pdf::sample::pdf(&pdf::sample::Spec::default())).unwrap();
        let fd = OwnedFd::from(File::open(&path).unwrap());
        let blob = tool.request_with("db", "put_blob", Value::Null, vec![fd], None).await.unwrap();
        let data =
            json!({"blob": {"$blob": blob.result["hash"]}, "type": "application/pdf", "title": "Sample"});
        let doc = tool.request("db", "create", json!({"type": "Document", "data": data})).await.unwrap();
        let doc = doc["id"].as_str().unwrap().to_owned();
        Setup { dir, bus, tool, perm, doc }
    }

    /// Print the Document as `params` say: the job's number.
    async fn print(&self, params: Value) -> Result<u64, CallError> {
        print_as(&self.tool, &self.doc, params).await
    }

    /// Let `app` read Documents.
    async fn grant(&self, app: &str) {
        let grant =
            json!({"id": 1, "app": app, "type": "Document", "access": ["read"], "granted": 0, "by": "t"});
        let table = json!({"version": 1, "grants": [grant]});
        self.perm.publish(protocol::perm::GRANTS_TOPIC, table).await.unwrap();
    }
}

async fn print_as(who: &Client, doc: &str, mut params: Value) -> Result<u64, CallError> {
    params["doc"] = json!(doc);
    who.request(SERVICE, "print", params).await.map(|r| r["job"].as_u64().unwrap())
}

/// Jobs as `watch` tells them, and as it last did: it's silent while nothing changes.
struct Watch(Stream, PrintJobs);

impl Watch {
    async fn start(who: &Client) -> Watch {
        Watch(who.request_stream(SERVICE, "watch", Value::Null).await.unwrap(), PrintJobs::default())
    }

    /// Job `id`, once `is` is true of it.
    async fn until(&mut self, id: u64, what: &str, is: impl Fn(&PrintJob) -> bool) -> PrintJob {
        let wait = async {
            loop {
                if let Some(job) = self.1.jobs.iter().find(|j| j.id == id && is(j)) {
                    return job.clone();
                }
                let part = self.0.next().await.expect("watching").unwrap();
                self.1 = serde_json::from_value(part).unwrap();
            }
        };
        match tokio::time::timeout(Duration::from_secs(30), wait).await {
            Ok(job) => job,
            Err(_) => panic!("job {id} never was {what}: {:?}", self.1),
        }
    }

    async fn over(&mut self, id: u64) -> PrintJob {
        self.until(id, "over", |j| j.state.over()).await
    }
}

fn code_of(result: Result<u64, CallError>) -> String {
    result.expect_err("refused").code().to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_document_prints_and_says_how_it_goes() {
    let (uri, laser) = laser(|_| {});
    let s = Setup::start("prints", vec![advert("a", &uri)]).await;
    let mut watch = Watch::start(&s.tool).await;
    // The only printer is the default one.
    let id = s.print(json!({"sides": "long", "copies": 2})).await.unwrap();
    let done = watch.over(id).await;
    assert_eq!((done.state, done.error.as_deref()), (PrintState::Done, None));
    assert_eq!((done.pages, done.sent, done.title.as_str()), (3, 3, "Sample"));
    assert_eq!((done.printer.as_str(), done.printer_name.as_str()), ("a", "Laser a"));
    assert_eq!(asked(&laser), [CREATE_JOB, SEND_DOCUMENT]);
    let laser = laser.lock().unwrap();
    let create = &laser.asked.iter().find(|a| a.0 == CREATE_JOB).unwrap().1;
    let of = |tag, name: &str| create.first_of(tag).and_then(|g| g.get(name)).map(|a| a.value().to_string());
    assert_eq!(of(DelimiterTag::JobAttributes, "copies").unwrap(), "2");
    assert_eq!(of(DelimiterTag::JobAttributes, "sides").unwrap(), "two-sided-long-edge");
    assert_eq!(of(DelimiterTag::OperationAttributes, "job-name").unwrap(), "Sample");
    assert_eq!(of(DelimiterTag::OperationAttributes, "requesting-user-name").unwrap(), "idealos");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_printer_that_takes_jobs_whole_and_says_little_is_sent_one() {
    let (uri, laser) = laser(|l| (l.makes_jobs, l.job_state) = (false, None));
    let s = Setup::start("whole", vec![advert("a", &uri)]).await;
    let mut watch = Watch::start(&s.tool).await;
    let id = s.print(json!({"pages": [2, 2]})).await.unwrap();
    let done = watch.over(id).await;
    assert_eq!((done.state, done.pages), (PrintState::Done, 1));
    assert_eq!(asked(&laser), [PRINT_JOB]);
}

#[tokio::test(flavor = "multi_thread")]
async fn out_of_paper_holds_a_job_up_until_theres_more() {
    let (uri, laser) =
        laser(|l| (l.stuck, l.reasons) = (true, vec!["media-empty-error", "toner-low-warning"]));
    let s = Setup::start("paper", vec![advert("a", &uri)]).await;
    let mut watch = Watch::start(&s.tool).await;
    let first = s.print(json!({})).await.unwrap();
    let second = s.print(json!({})).await.unwrap();
    let held = watch.until(first, "held up", |j| j.problem.is_some()).await;
    assert_eq!((held.state, held.problem.as_deref()), (PrintState::Sending, Some("out of paper")));
    let held = watch.until(second, "waiting", |j| j.state == PrintState::Waiting).await;
    assert_eq!(held.problem, None, "it's behind the first");
    {
        let mut l = laser.lock().unwrap();
        (l.stuck, l.reasons) = (false, vec!["none"]);
    }
    for id in [first, second] {
        let done = watch.over(id).await;
        assert_eq!((done.state, done.problem), (PrintState::Done, None));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn jobs_are_cancelled_waiting_sending_or_printing() {
    let (uri, laser) = laser(|l| l.stuck = true);
    let s = Setup::start("cancel", vec![advert("a", &uri)]).await;
    let mut watch = Watch::start(&s.tool).await;
    let cancel = async |id: u64| s.tool.request(SERVICE, "cancel", json!({"job": id})).await.unwrap();
    let sending = s.print(json!({})).await.unwrap();
    let waiting = s.print(json!({})).await.unwrap();
    watch.until(sending, "sending", |j| j.pages > 0).await;
    cancel(waiting).await;
    assert_eq!(watch.over(waiting).await.state, PrintState::Cancelled);
    cancel(sending).await;
    assert_eq!(watch.over(sending).await.state, PrintState::Cancelled);
    assert!(asked(&laser).contains(&CANCEL_JOB), "the printer is told");
    // All sent, and printing.
    {
        let mut l = laser.lock().unwrap();
        (l.stuck, l.job_state) = (false, Some(PROCESSING));
        l.asked.clear();
    }
    let printing = s.print(json!({})).await.unwrap();
    watch.until(printing, "printing", |j| j.state == PrintState::Printing).await;
    cancel(printing).await;
    assert_eq!(watch.over(printing).await.state, PrintState::Cancelled);
    assert_eq!(asked(&laser), [CREATE_JOB, SEND_DOCUMENT, CANCEL_JOB]);
    cancel(printing).await; // Too late, and harmless.
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_that_cant_print_says_why() {
    let (refuses, _r) = laser(|l| l.refuses = true);
    let (aborts, _a) = laser(|l| (l.job_state, l.reasons) = (Some(ABORTED), vec!["media-jam-error"]));
    let off = TcpListener::bind("127.0.0.1:0").unwrap();
    let off_uri = format!("ipp://127.0.0.1:{}/ipp/print", off.local_addr().unwrap().port());
    drop(off);
    let printers = vec![advert("refuses", &refuses), advert("aborts", &aborts), advert("off", &off_uri)];
    let s = Setup::start("fails", printers).await;
    let mut watch = Watch::start(&s.tool).await;
    for (params, why) in [
        (json!({"printer": "refuses"}), "refused"),
        (json!({"printer": "aborts"}), "paper is jammed"),
        (json!({"printer": "off"}), "isn't answering"),
        (json!({"printer": "aborts", "pages": [1, 9]}), "it has 3 pages"),
        (json!({"printer": "aborts", "color": true}), "doesn't print in colour"),
        (json!({"printer": "aborts", "copies": 50}), "at most 20 copies"),
    ] {
        let id = s.print(params.clone()).await.unwrap();
        let job = watch.over(id).await;
        let error = job.error.unwrap_or_default();
        assert!(job.state == PrintState::Failed && error.contains(why), "{params}: {:?} {error}", job.state);
    }
    for params in [json!({"copies": 0}), json!({"pages": [3, 1]}), json!({"paper": "letter"})] {
        assert_eq!(code_of(s.print(params.clone()).await), BAD_REQUEST, "{params}");
    }
    assert_eq!(code_of(s.print(json!({})).await), code::NO_PRINTER, "three printers, and no default");
    assert_eq!(code_of(s.print(json!({"printer": "x"})).await), code::NO_PRINTER);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_printer_that_falls_silent_fails_the_job() {
    let (uri, laser) = laser(|l| l.job_state = Some(PROCESSING));
    let s = Setup::start("silent", vec![advert("a", &uri)]).await;
    let mut watch = Watch::start(&s.tool).await;
    let id = s.print(json!({})).await.unwrap();
    watch.until(id, "printing", |j| j.state == PrintState::Printing).await;
    // Switched off: it takes connections, but says nothing.
    let held = laser.clone();
    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    let holding = std::thread::spawn(move || {
        let _silent = held.lock().unwrap();
        let _ = stopped.recv();
    });
    let failed = watch.over(id).await;
    assert!(failed.error.as_deref().unwrap().contains("isn't answering"), "{failed:?}");
    stop.send(()).unwrap();
    holding.join().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn printers_are_listed_with_the_default_and_what_they_can_do() {
    let (uri, _laser) = laser(|l| l.reasons = vec!["toner-low-warning"]);
    let mut secure = advert("s", "ipps://127.0.0.1/ipp/print");
    secure.name = "Secure".into();
    let s = Setup::start("lists", vec![advert("a", &uri), advert("b", &uri), secure]).await;
    let list = async || {
        let found = s.tool.request(SERVICE, "printers", Value::Null).await.unwrap();
        let found: PrintersResult = serde_json::from_value(found).unwrap();
        let default = found.printers.iter().find(|p| p.default).map(|p| p.id.clone());
        (found, default)
    };
    let (found, default) = list().await;
    let usable: Vec<(&str, bool)> = found.printers.iter().map(|p| (p.id.as_str(), p.usable)).collect();
    assert_eq!(usable, [("a", true), ("b", true), ("s", false)]);
    assert_eq!(default, None, "two to choose from");
    let set = async |id: &str| {
        let data = json!({"key": "print.default", "value": {"id": id, "name": "Mine"}});
        s.tool.request("db", "create", json!({"type": "Setting", "data": data})).await.unwrap();
    };
    set("b").await;
    assert_eq!(list().await.1.as_deref(), Some("b"));
    let details = s.tool.request(SERVICE, "printer", Value::Null).await.unwrap();
    let details: PrinterDetails = serde_json::from_value(details).unwrap();
    assert_eq!((details.id.as_str(), details.color, details.copies), ("b", false, 20));
    assert_eq!(details.sides, [PrintSides::One, PrintSides::Long]);
    assert_eq!(details.paper.len(), 2, "not the custom one");
    assert_eq!((details.stopped, details.problems), (false, vec!["toner or ink is low".to_string()]));
    assert_eq!(code_of(s.print(json!({"printer": "s"})).await), code::NO_PRINTER);
    set("gone").await;
    let (found, default) = list().await;
    assert_eq!((default, found.missing_default.map(|d| d.name)), (None, Some("Mine".into())));
    assert_eq!(code_of(s.print(json!({})).await), code::NO_PRINTER);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_app_prints_only_what_it_may_read_on_printers_that_were_found() {
    let (uri, laser) = laser(|l| l.job_state = Some(PROCESSING));
    let s = Setup::start("apps", vec![advert("a", &uri)]).await;
    let reader = s.bus.app("org.idealos.reader").await;
    let other = s.bus.app("org.idealos.other").await;
    assert_eq!(code_of(print_as(&reader, &s.doc, json!({})).await), PERMISSION_DENIED);
    s.grant("org.idealos.reader").await;
    // The grant goes to dbd by way of the broker.
    let mut id = Err(String::new());
    for _ in 0..100 {
        id = print_as(&reader, &s.doc, json!({})).await.map_err(|e| e.to_string());
        if id.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let id = id.unwrap();
    let sent = laser.lock().unwrap().asked.len();
    for printer in [uri.as_str(), "ipp://example.com/ipp/print", "Laser a"] {
        let refused = print_as(&reader, &s.doc, json!({"printer": printer})).await;
        assert_eq!(code_of(refused), code::NO_PRINTER, "{printer}");
    }
    assert!(laser.lock().unwrap().asked.len() >= sent);
    // It sees its job, and another app doesn't, and can't cancel it.
    let mut watch = Watch::start(&reader).await;
    let job = watch.until(id, "printing", |j| j.state == PrintState::Printing).await;
    assert_eq!(job.app.as_deref(), Some("org.idealos.reader"));
    assert_eq!(other.request(SERVICE, "jobs", Value::Null).await.unwrap(), json!({"jobs": []}));
    let cancel = json!({"job": id});
    assert_eq!(other.request(SERVICE, "cancel", cancel.clone()).await.unwrap_err().code(), BAD_REQUEST);
    reader.request(SERVICE, "cancel", cancel).await.unwrap();
    assert_eq!(watch.over(id).await.state, PrintState::Cancelled);
}
