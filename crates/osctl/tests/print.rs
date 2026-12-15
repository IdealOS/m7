//! `osctl print` with real processes and a pretend printer: session starts busd,
//! permd, dbd and printd, osctl has printd print a Document, which the sandboxed
//! `pdf-worker` draws, and printd sends it to an IPP printer on a loopback port, which keeps what it
//! was sent.
//!
//! Needs session, busd, permd, dbd, printd and pdf-worker next to osctl's binary, which
//! `cargo test --workspace` (and `make test`) builds.

use std::io::{BufRead, BufReader, Cursor, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use ipp::attribute::{IppAttribute, IppAttributes};
use ipp::model::{DelimiterTag, IppVersion, StatusCode};
use ipp::parser::IppParser;
use ipp::request::IppRequestResponse;
use ipp::value::IppValue;

/// What the printer was asked: the operation, its attributes, and the job.
struct Asked {
    operation: i16,
    attributes: IppAttributes,
    job: Vec<u8>,
}

/// A printer like a small mono laser: raster only, 8-bit grey, backs turned round.
/// It refuses jobs if `refuses`. Its address, and what it's asked.
fn printer(refuses: bool) -> (String, Receiver<Asked>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let uri = format!("ipp://127.0.0.1:{}/ipp/print", listener.local_addr().unwrap().port());
    let (tell, asked) = channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let _ = answer(stream.unwrap(), refuses, &tell);
        }
    });
    (uri, asked)
}

fn answer(mut to: TcpStream, refuses: bool, tell: &std::sync::mpsc::Sender<Asked>) -> std::io::Result<()> {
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
        None => loop {
            line.clear();
            from.read_line(&mut line)?;
            let n = usize::from_str_radix(line.trim(), 16).map_err(std::io::Error::other)?;
            let at = body.len();
            body.resize(at + n, 0);
            from.read_exact(&mut body[at..])?;
            from.read_line(&mut line)?;
            if n == 0 {
                break;
            }
        },
    }
    let (header, attributes, rest) = IppParser::new(Cursor::new(body)).parse_parts().unwrap();
    let mut job = Vec::new();
    rest.into_inner().read_to_end(&mut job)?;
    let operation = header.operation_or_status;
    let status = if refuses && operation == 2 {
        StatusCode::ClientErrorDocumentFormatError
    } else {
        StatusCode::SuccessfulOk
    };
    let mut reply = IppRequestResponse::new_response(IppVersion::v2_0(), status, header.request_id).unwrap();
    let mut add = |tag, name: &str, values: Vec<IppValue>| {
        reply.attributes_mut().add(tag, IppAttribute::with_name(name, IppValue::Array(values)).unwrap());
    };
    let words = |all: &[&str]| all.iter().map(|k| IppValue::new_keyword(*k).unwrap()).collect();
    let on = DelimiterTag::PrinterAttributes;
    if operation == 2 {
        add(DelimiterTag::JobAttributes, "job-id", vec![IppValue::Integer(42)]);
    } else {
        add(
            on,
            "printer-make-and-model",
            vec![IppValue::new_text_without_language("Pretend Laser").unwrap()],
        );
        let formats = ["image/urf", "image/pwg-raster"];
        let formats = formats.map(|f| IppValue::new_mime_media_type(f).unwrap());
        add(on, "document-format-supported", formats.into());
        add(on, "pwg-raster-document-type-supported", words(&["sgray_8"]));
        let dpi = [100, 600].map(|d| IppValue::new_resolution(d, d, 3));
        add(on, "pwg-raster-document-resolution-supported", dpi.into());
        // It takes 100 dpi raster, but not a job that says so.
        add(on, "printer-resolution-supported", vec![IppValue::new_resolution(600, 600, 3)]);
        add(on, "pwg-raster-document-sheet-back", words(&["rotated"]));
        add(on, "media-default", words(&["na_letter_8.5x11in"]));
        add(on, "media-left-margin-supported", vec![IppValue::Integer(432)]);
        add(on, "sides-supported", words(&["one-sided", "two-sided-long-edge"]));
        add(on, "job-creation-attributes-supported", words(&["media", "sides", "printer-resolution"]));
    }
    let _ = tell.send(Asked { operation, attributes, job });
    let reply = reply.to_bytes();
    write!(
        to,
        "HTTP/1.1 200 OK\r\nContent-Type: application/ipp\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        reply.len()
    )?;
    to.write_all(&reply)
}

fn sibling(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_BIN_EXE_osctl")).with_file_name(name);
    assert!(path.exists(), "{} is missing; run `cargo build --workspace` first", path.display());
    path
}

/// A running system, in a directory of its own.
struct System {
    dir: PathBuf,
    session: Child,
}

impl Drop for System {
    fn drop(&mut self) {
        // SAFETY: a signal to the session this started.
        unsafe { libc::kill(self.session.id() as i32, libc::SIGTERM) };
        let _ = self.session.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl System {
    fn start(name: &str) -> System {
        // Short: Unix socket paths are limited to about 100 bytes on macOS.
        let dir = std::env::temp_dir().join(format!("pr-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("data")).unwrap();
        let conf = dir.join("session.conf");
        let text = format!(
            "bus   always  bus=broker  {} --socket {}\n\
             perm  always  bus=system  {}\n\
             db    always  bus=system  {}\n\
             print always  bus=system  {} --no-find\n",
            sibling("busd").display(),
            dir.join("bus").display(),
            sibling("permd").display(),
            sibling("dbd").display(),
            sibling("printd").display(),
        );
        std::fs::write(&conf, text).unwrap();
        let log = std::fs::File::create(dir.join("session.log")).unwrap();
        let session = Command::new(sibling("session"))
            .arg(&conf)
            .env("XDG_DATA_HOME", dir.join("data"))
            .stderr(log)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        System { dir, session }
    }

    fn osctl(&self, args: &[&str]) -> (bool, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_osctl"))
            .arg("--socket")
            .arg(self.dir.join("bus"))
            .args(args)
            .env_remove("IDEALOS_BUS_FD")
            .output()
            .unwrap();
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        (out.status.success(), text(&out.stdout) + &text(&out.stderr))
    }

    /// Store the sample PDF (three pages, the last landscape): its document's id.
    fn document(&self) -> String {
        let file = self.dir.join("sample.pdf");
        std::fs::write(&file, pdf::sample::pdf(&pdf::sample::Spec::default())).unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        let ask = |args: &[&str]| loop {
            let (ok, said) = self.osctl(args);
            if ok {
                break said;
            }
            assert!(Instant::now() < deadline, "osctl {args:?}: {said}");
            std::thread::sleep(Duration::from_millis(100));
        };
        ask(&["print", "jobs"]);
        let said = ask(&["db", "put-blob", file.to_str().unwrap()]);
        let hash = said.split(|c: char| !c.is_ascii_hexdigit()).find(|w| w.len() == 64).expect("a hash");
        let data =
            format!(r#"{{"blob": {{"$blob": "{hash}"}}, "type": "application/pdf", "title": "Sample"}}"#);
        let said = ask(&["db", "create", "Document", &data]);
        let id = said.split('"').skip_while(|w| *w != "id").nth(2).expect("an id");
        id.to_owned()
    }
}

/// The pages of a raster: each one's header words at `at`, by walking the rows.
fn pages(job: &[u8], at: &[usize]) -> Vec<Vec<u32>> {
    assert_eq!(&job[..4], b"RaS2");
    let (mut rest, mut out) = (&job[4..], Vec::new());
    while !rest.is_empty() {
        let word = |at: usize| u32::from_be_bytes(rest[at..at + 4].try_into().unwrap());
        let (width, height) = (word(372), word(376));
        out.push(at.iter().map(|&a| word(a)).collect());
        rest = &rest[1796..];
        let mut y = 0;
        while y < height {
            y += u32::from(rest[0]) + 1;
            rest = &rest[1..];
            let mut x = 0;
            while x < width {
                let n = u32::from(rest[0]);
                let (across, bytes) = if n < 128 { (n + 1, 1) } else { (257 - n, 257 - n as usize) };
                x += across;
                rest = &rest[1 + bytes..];
            }
            assert_eq!(x, width);
        }
        assert_eq!(y, height);
    }
    out
}

#[test]
fn a_document_is_sent_as_raster_the_printer_takes() {
    let system = System::start("sent");
    let doc = system.document();
    let (uri, asked) = printer(false);
    let (ok, said) = system.osctl(&["print", &doc, "--printer", &uri, "--sides", "long", "--dpi", "100"]);
    assert!(ok, "{said}");
    assert!(said.contains("job 1: printed 3 pages on 127.0.0.1"), "{said}");
    let first = asked.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!((first.operation, first.job.len()), (0x0b, 0), "asked what it takes first");
    // It may be asked how it is meanwhile.
    let job = asked.iter().find(|a| a.operation != 0x0b).unwrap();
    assert_eq!(job.operation, 2, "then Print-Job");
    let of = |tag, name: &str| {
        job.attributes.first_of(tag).and_then(|g| g.get(name)).map(|a| a.value().to_string())
    };
    assert_eq!(of(DelimiterTag::OperationAttributes, "document-format").unwrap(), "image/pwg-raster");
    assert_eq!(of(DelimiterTag::JobAttributes, "sides").unwrap(), "two-sided-long-edge");
    assert_eq!(of(DelimiterTag::JobAttributes, "media").unwrap(), "na_letter_8.5x11in");
    assert_eq!(of(DelimiterTag::JobAttributes, "print-color-mode"), None, "it never said it knows that one");
    assert_eq!(of(DelimiterTag::JobAttributes, "printer-resolution"), None, "nor that resolution");
    // Width, height, colour space, pages, and how the page is mirrored: the back only.
    let minus = u32::MAX;
    assert_eq!(
        pages(&job.job, &[372, 376, 400, 452, 456, 460]),
        [[850, 1100, 18, 3, 1, 1], [850, 1100, 18, 3, minus, minus], [850, 1100, 18, 3, 1, 1]]
    );
}

#[test]
fn a_refusal_is_reported_and_out_writes_a_file() {
    let system = System::start("refused");
    let doc = system.document();
    let (uri, _asked) = printer(true);
    let (ok, said) = system.osctl(&["print", &doc, "--printer", &uri, "--dpi", "100"]);
    assert!(!ok && said.contains("the printer refused"), "{said}");
    let (ok, said) = system.osctl(&["print", &doc, "--printer", &uri, "--color", "yes"]);
    assert!(!ok && said.contains("doesn't print in colour"), "{said}");
    let (ok, said) = system.osctl(&["print", &doc, "--printer", &uri, "--pages", "3-4"]);
    assert!(!ok && said.contains("it has 3 pages"), "{said}");
    let file = system.dir.join("job.pwg");
    let to = file.to_str().unwrap();
    let (ok, said) =
        system.osctl(&["print", &doc, "--printer", &uri, "--dpi", "100", "--pages", "2", "--out", to]);
    assert!(ok, "{said}");
    assert_eq!(pages(&std::fs::read(&file).unwrap(), &[372, 452]), [[850, 1]]);
}
