//! printd with dbd on a real broker, the real sandboxed `pdf-worker`, and a pretend
//! IPP printer on a loopback port: what it's sent, the queue, running out of paper,
//! cancelling, failing, and what apps may do.
//!
//! Needs `pdf-worker`, which `cargo test --workspace` (and `make test`) builds.

use std::fs::File;
use std::io::{BufRead, BufReader, Cursor, Read, Seek, SeekFrom, Write};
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
use protocol::bus::code::{BAD_REQUEST, LIMIT_EXCEEDED, PERMISSION_DENIED};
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
    /// What the pretend compositor is asked, with a way to answer.
    asked: tokio::sync::mpsc::UnboundedReceiver<Incoming>,
    compositor: Client,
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
        let compositor = bus.system().await;
        compositor.claim(protocol::scene::SERVICE).await.unwrap();
        let mut requests = compositor.take_requests().unwrap();
        let (tell, asked) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Some(incoming) = requests.next().await {
                let _ = tell.send(incoming);
            }
        });
        let db_bus = bus.system().await;
        db_bus.claim(protocol::db::SERVICE).await.unwrap();
        let db = dir.join("test.db");
        tokio::spawn(dbd::serve(db_bus, db::Store::open(&db).unwrap(), dbd::Config::beside(&db)));
        let print_bus = bus.system().await;
        print_bus.claim(SERVICE).await.unwrap();
        let worker = PathBuf::from(env!("CARGO_BIN_EXE_printd")).with_file_name("pdf-worker");
        assert!(
            worker.exists() && worker.with_file_name("page-worker").exists(),
            "a worker is missing; run `cargo build --workspace` first"
        );
        let config = Config {
            find: Arc::new(move || Ok(printers.clone())),
            look: Duration::from_millis(50),
            patience: Duration::from_millis(1500),
            ..Config::new(worker.clone(), worker.with_file_name("page-worker"))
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
        Setup { dir, bus, tool, perm, doc, asked, compositor }
    }

    /// A document of type `doc_type` with `bytes` as its file.
    async fn add(&self, doc_type: &str, bytes: &[u8], mut data: Value) -> String {
        let path = self.dir.join("added");
        std::fs::write(&path, bytes).unwrap();
        let fd = OwnedFd::from(File::open(&path).unwrap());
        let blob = self.tool.request_with("db", "put_blob", Value::Null, vec![fd], None).await.unwrap();
        data["blob"] = json!({"$blob": blob.result["hash"]});
        let doc = self.tool.request("db", "create", json!({"type": doc_type, "data": data})).await.unwrap();
        doc["id"].as_str().unwrap().to_owned()
    }

    /// The next print dialog: the request, and what it's about.
    async fn dialog(&mut self) -> (u64, Value) {
        let next = tokio::time::timeout(Duration::from_secs(30), self.asked.recv()).await;
        match next.expect("a dialog").unwrap() {
            Incoming::Request { id, method, params, from, .. } => {
                assert_eq!(method, "ask_print");
                assert_eq!(from, Some(protocol::Sender::Service("print".into())));
                (id, params)
            }
            other => panic!("not a dialog: {other:?}"),
        }
    }

    /// Answer dialog `id` with Print on printer `a`, changed by `with`.
    async fn choose(&self, id: u64, with: Value) {
        let mut chosen = json!({"printer": "a", "copies": 1, "sides": "one", "color": false});
        chosen.as_object_mut().unwrap().extend(with.as_object().unwrap().clone());
        self.compositor.respond(id, Ok(json!({ "chosen": chosen }))).await.unwrap();
    }

    /// Print the Document as `params` say: the job's number.
    async fn print(&self, params: Value) -> Result<u64, CallError> {
        print_as(&self.tool, &self.doc, params).await
    }

    /// Let Reader read Documents, and Settings see every print job.
    async fn grant(&self) {
        let grants = json!([
            {"id": 1, "app": READER, "type": "Document", "access": ["read"], "granted": 0, "by": "t"},
            {"id": 2, "app": SETTINGS, "capability": "printers", "granted": 0, "by": "t"},
        ]);
        let table = json!({"version": 1, "grants": grants});
        self.perm.publish(protocol::perm::GRANTS_TOPIC, table).await.unwrap();
    }
}

const READER: &str = "org.moxon-os.reader";
const SETTINGS: &str = "org.moxon-os.settings";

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

#[tokio::test]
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
    assert_eq!(of(DelimiterTag::OperationAttributes, "requesting-user-name").unwrap(), "moxon");
}

#[tokio::test]
async fn a_printer_that_takes_jobs_whole_and_says_little_is_sent_one() {
    let (uri, laser) = laser(|l| (l.makes_jobs, l.job_state) = (false, None));
    let s = Setup::start("whole", vec![advert("a", &uri)]).await;
    let mut watch = Watch::start(&s.tool).await;
    let id = s.print(json!({"pages": [2, 2]})).await.unwrap();
    let done = watch.over(id).await;
    assert_eq!((done.state, done.pages), (PrintState::Done, 1));
    assert_eq!(asked(&laser), [PRINT_JOB]);
}

#[tokio::test]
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

#[tokio::test]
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

#[tokio::test]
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

#[tokio::test]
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

#[tokio::test]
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

#[tokio::test]
async fn an_app_prints_what_it_may_read_as_the_user_says() {
    let (uri, laser) = laser(|l| l.job_state = Some(PROCESSING));
    let mut s = Setup::start("apps", vec![advert("a", &uri)]).await;
    let app = json!({"type": "App", "data": {"id": READER, "name": "Reader"}});
    s.tool.request("db", "create", app).await.unwrap();
    let (reader, other) = (s.bus.app(READER).await, s.bus.app("org.moxon-os.other").await);
    let doc = s.doc.clone();
    let ask = |who: &Client| {
        let (who, params) = (who.clone(), json!({"doc": doc, "sides": "short"}));
        tokio::spawn(async move { who.request(SERVICE, "ask", params).await })
    };
    assert_eq!(ask(&reader).await.unwrap().unwrap_err().code(), PERMISSION_DENIED, "it can't read it");
    let direct = print_as(&reader, &s.doc, json!({})).await;
    assert_eq!(code_of(direct), PERMISSION_DENIED, "nor print without the dialog");
    s.grant().await;
    // The grant goes to dbd by way of the broker.
    for _ in 0..100 {
        if reader.request("db", "get", json!({"id": s.doc})).await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(code_of(print_as(&reader, &s.doc, json!({})).await), PERMISSION_DENIED, "nor then");

    // Cancelled, nothing prints.
    let asking = ask(&reader);
    let (id, about) = s.dialog().await;
    assert_eq!(about, json!({"name": "Reader", "title": "Sample", "size": [21590, 27940], "sides": "short"}));
    assert_eq!(ask(&reader).await.unwrap().unwrap_err().code(), LIMIT_EXCEEDED, "one dialog at a time");
    s.compositor.respond(id, Ok(json!({}))).await.unwrap();
    assert_eq!(asking.await.unwrap().unwrap(), json!({}));
    assert_eq!(asked(&laser), [0i16; 0]);

    // Given up on, the dialog goes.
    let asking = ask(&reader);
    let (id, _) = s.dialog().await;
    asking.abort();
    assert!(matches!(s.asked.recv().await, Some(Incoming::Cancel { id: gone }) if gone == id));

    let asking = ask(&reader);
    let (id, _) = s.dialog().await;
    s.choose(id, json!({"pages": [1, 2], "sides": "long", "copies": 3})).await;
    let job = asking.await.unwrap().unwrap()["job"].as_u64().unwrap();
    // It sees its job, and another app doesn't, and can't cancel it.
    let mut watch = Watch::start(&reader).await;
    let printing = watch.until(job, "printing", |j| j.state == PrintState::Printing).await;
    assert_eq!((printing.app.as_deref(), printing.pages), (Some(READER), 2));
    {
        let laser = laser.lock().unwrap();
        let create = &laser.asked.iter().find(|a| a.0 == CREATE_JOB).unwrap().1;
        let of = |name: &str| {
            create.first_of(DelimiterTag::JobAttributes)?.get(name).map(|a| a.value().to_string())
        };
        assert_eq!(
            (of("copies").as_deref(), of("sides").as_deref()),
            (Some("3"), Some("two-sided-long-edge"))
        );
    }
    assert_eq!(other.request(SERVICE, "jobs", Value::Null).await.unwrap(), json!({"jobs": []}));
    let cancel = json!({ "job": job });
    assert_eq!(other.request(SERVICE, "cancel", cancel.clone()).await.unwrap_err().code(), BAD_REQUEST);
    // Settings sees and cancels everyone's.
    let settings = s.bus.app(SETTINGS).await;
    Watch::start(&settings).await.until(job, "seen", |_| true).await;
    settings.request(SERVICE, "cancel", cancel).await.unwrap();
    assert_eq!(watch.over(job).await.state, PrintState::Cancelled);
}

#[tokio::test]
async fn a_picture_prints_and_a_note_doesnt() {
    let (uri, laser) = laser(|_| {});
    let s = Setup::start("picture", vec![advert("a", &uri)]).await;
    let mut png = Vec::new();
    let mut e = png::Encoder::new(&mut png, 60, 40);
    e.set_color(png::ColorType::Rgb);
    e.write_header().unwrap().write_image_data(&[90; 60 * 40 * 3]).unwrap();
    let source = json!({"path": "/home/me/Pictures/beans.png"});
    let picture = s.add("Image", &png, json!({"type": "image/png", "source": source})).await;
    let heic = s.add("Image", b"\0\0\0\x18ftypheic", json!({"type": "image/heic"})).await;
    let note = s.add("Note", b"hello", json!({})).await;
    let mut watch = Watch::start(&s.tool).await;
    let id = print_as(&s.tool, &picture, json!({})).await.unwrap();
    let done = watch.over(id).await;
    assert_eq!((done.state, done.pages, done.title.as_str()), (PrintState::Done, 1, "beans.png"), "{done:?}");
    assert_eq!(asked(&laser), [CREATE_JOB, SEND_DOCUMENT]);
    let id = print_as(&s.tool, &heic, json!({})).await.unwrap();
    assert_eq!(watch.over(id).await.state, PrintState::Failed);
    assert_eq!(code_of(print_as(&s.tool, &note, json!({})).await), BAD_REQUEST);
}

#[tokio::test]
async fn an_app_prints_what_has_no_pages_of_its_own() {
    let (uri, laser) = laser(|_| {});
    let mut s = Setup::start("pages", vec![advert("a", &uri)]).await;
    let mail = s.bus.app("org.moxon-os.mail").await;
    let ask = |page: Value| {
        let mail = mail.clone();
        tokio::spawn(async move { mail.request(SERVICE, "ask", json!({ "page": page })).await })
    };
    let text: String = (0..150).map(|n| format!("Line {n}\n")).collect();
    let letter = json!({"title": "A letter", "text": text, "heading": [{"label": "From:", "text": "Ann"}]});
    let asking = ask(letter.clone());
    let (id, about) = s.dialog().await;
    assert_eq!((&about["title"], &about["pages"]), (&json!("A letter"), &json!(4)), "{about}");
    assert_eq!(about.get("size"), None, "it's made for whatever paper is chosen");
    s.choose(id, json!({})).await;
    let job = asking.await.unwrap().unwrap()["job"].as_u64().unwrap();
    let mut watch = Watch::start(&mail).await;
    let done = watch.over(job).await;
    assert_eq!((done.state, done.pages, done.title.as_str()), (PrintState::Done, 4, "A letter"), "{done:?}");
    assert_eq!(asked(&laser), [CREATE_JOB, SEND_DOCUMENT]);

    // On other paper, it's split again to suit: postcards take many more.
    let asking = ask(letter);
    let (id, _) = s.dialog().await;
    s.choose(id, json!({"paper": "na_index-4x6_4x6in"})).await;
    let job = asking.await.unwrap().unwrap()["job"].as_u64().unwrap();
    let done = watch.over(job).await;
    assert!(done.pages > 6, "{done:?}");

    // A table is split to suit the paper too, with its sides turned if it asks.
    let cells: Vec<Value> = (0..60).map(|n| json!({"row": n, "column": 0, "text": "x"})).collect();
    let table = json!({"columns": [90, 90], "rows": 60, "rowHeight": 24, "textSize": 13, "headRows": 1,
        "sideways": true, "cells": cells});
    let asking = ask(json!({"title": "Budget", "table": table}));
    let (id, about) = s.dialog().await;
    assert_eq!((&about["title"], &about["pages"]), (&json!("Budget"), &json!(3)), "{about}");
    s.choose(id, json!({})).await;
    let job = asking.await.unwrap().unwrap()["job"].as_u64().unwrap();
    let done = watch.over(job).await;
    assert_eq!((done.state, done.pages), (PrintState::Done, 3), "{done:?}");

    // A picture it can't read is a box, not a failure; what isn't a page is refused,
    // with no dialog.
    let blob = s.add("Note", b"secret", json!({})).await;
    let blob = s.tool.request("db", "get", json!({"id": blob})).await.unwrap();
    let hash = blob["data"]["blob"]["$blob"].clone();
    let asking = ask(json!({"title": "", "text": "x", "images": {"a": hash}}));
    let (id, about) = s.dialog().await;
    assert_eq!(about["pages"], json!(1));
    s.compositor.respond(id, Ok(json!({}))).await.unwrap();
    assert_eq!(asking.await.unwrap().unwrap(), json!({}));
    let code = |r: Result<Value, CallError>| r.unwrap_err().code().to_owned();
    assert_eq!(code(ask(json!({"title": "x", "html": {"nodes": 1}})).await.unwrap()), "unprintable");
    assert_eq!(code(mail.request(SERVICE, "ask", json!({})).await), BAD_REQUEST);
}

/// Stand in for importd: each PDF it's sent and its params, answered as `answer` says.
async fn importing(
    s: &Setup,
    answer: Result<Value, protocol::BusError>,
) -> tokio::sync::mpsc::UnboundedReceiver<(Value, Vec<u8>)> {
    let import = s.bus.system().await;
    import.claim(protocol::import::SERVICE).await.unwrap();
    let mut requests = import.take_requests().unwrap();
    let (tell, told) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(Incoming::Request { id, method, params, fds, .. }) = requests.next().await {
            assert_eq!(method, "save_pdf");
            let mut pdf = Vec::new();
            let mut file = File::from(fds.into_iter().next().unwrap());
            file.seek(SeekFrom::Start(0)).unwrap();
            file.read_to_end(&mut pdf).unwrap();
            // Slow enough for the app to go meanwhile.
            tokio::time::sleep(Duration::from_millis(100)).await;
            let _ = import.respond(id, answer.clone()).await;
            let _ = tell.send((params, pdf));
        }
    });
    told
}

#[tokio::test]
async fn an_app_s_page_is_saved_as_a_pdf_when_the_user_says_so() {
    // No printers at all.
    let mut s = Setup::start("saves", vec![]).await;
    let app = json!({"type": "App", "data": {"id": "org.moxon-os.mail", "name": "Mail"}});
    s.tool.request("db", "create", app).await.unwrap();
    let mail = s.bus.app("org.moxon-os.mail").await;
    let mut told = importing(&s, Ok(json!({"doc": "d1"}))).await;
    let ask = |params: Value| {
        let mail = mail.clone();
        tokio::spawn(async move { mail.request(SERVICE, "ask", params).await })
    };
    let text: String = (0..150).map(|n| format!("Line {n}\n")).collect();
    let page = json!({"page": {"title": "A letter", "text": text}});
    let save = |paper: &str| Ok(json!({"save": {"paper": paper}}));

    let asking = ask(page.clone());
    let (id, about) = s.dialog().await;
    assert_eq!(about["can_save"], json!(true));
    s.compositor.respond(id, save("na_letter_8.5x11in")).await.unwrap();
    // It hears that it was saved, and not which document it is.
    assert_eq!(asking.await.unwrap().unwrap(), json!({"saved": true}));
    let (params, bytes) = told.recv().await.unwrap();
    assert_eq!(params, json!({"title": "A letter", "from": "Mail"}));
    let letter = pdf::Document::open(bytes).unwrap();
    assert_eq!((letter.page_count(), letter.page_size(0)), (4, Some((612.0, 792.0))));

    // For other paper it's made again. The app goes, and it's saved all the same.
    let asking = ask(page.clone());
    let (id, _) = s.dialog().await;
    s.compositor.respond(id, save("iso_a4_210x297mm")).await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    asking.abort();
    let (_, bytes) = tokio::time::timeout(Duration::from_secs(30), told.recv()).await.unwrap().unwrap();
    let (w, h) = pdf::Document::open(bytes).unwrap().page_size(0).unwrap();
    assert!((w - 595.0).abs() < 1.0 && (h - 842.0).abs() < 1.0, "{w} {h}");

    // Cancelled, or for no such paper, nothing's saved.
    for (answer, code) in [(Ok(json!({})), None), (save("napkin"), Some(code::NOT_SAVED))] {
        // The dialog before may not be over yet for an app that went.
        let asking = ask(page.clone());
        let (id, _) = s.dialog().await;
        s.compositor.respond(id, answer).await.unwrap();
        match (asking.await.unwrap(), code) {
            (Ok(v), None) => assert_eq!(v, json!({})),
            (Err(e), Some(code)) => assert_eq!(e.code(), code),
            (other, _) => panic!("{other:?}"),
        }
    }
    assert!(told.try_recv().is_err());
    assert_eq!(mail.request(SERVICE, "jobs", Value::Null).await.unwrap(), json!({"jobs": []}));
}

/// Asks to print a page, answers to save it, and gives the error the app gets.
async fn fails(s: &mut Setup) -> (String, String) {
    let tool = s.tool.clone();
    let page = json!({"page": {"title": "x", "text": "y"}});
    let asking = tokio::spawn(async move { tool.request(SERVICE, "ask", page).await });
    let (id, _) = s.dialog().await;
    s.compositor.respond(id, Ok(json!({"save": {"paper": "na_letter_8.5x11in"}}))).await.unwrap();
    match asking.await.unwrap().unwrap_err() {
        CallError::Bus(e) => (e.code, e.message),
        e => panic!("{e}"),
    }
}

#[tokio::test]
async fn a_document_isnt_offered_to_be_saved_and_a_failed_save_says_why() {
    let mut s = Setup::start("unsaved", vec![]).await;
    let doc = json!({"doc": s.doc});
    let tool = s.tool.clone();
    let asking = tokio::spawn(async move { tool.request(SERVICE, "ask", doc).await });
    let (id, about) = s.dialog().await;
    assert_eq!(about.get("can_save"), None, "{about}");
    // Whatever the answer says.
    let save = json!({"save": {"paper": "na_letter_8.5x11in"}});
    s.compositor.respond(id, Ok(save)).await.unwrap();
    assert_eq!(asking.await.unwrap().unwrap(), json!({}));

    let (failed, _) = fails(&mut s).await;
    assert_eq!(failed, code::NOT_SAVED, "importd isn't running");
    let full = protocol::BusError { code: "unreachable".into(), message: "the disk is full".into() };
    let _told = importing(&s, Err(full)).await;
    assert_eq!(fails(&mut s).await, (code::NOT_SAVED.to_owned(), "the disk is full".to_owned()));
}
