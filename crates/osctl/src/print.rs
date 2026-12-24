//! `osctl print DOC`: print a stored PDF through printd, following the job to its end;
//! `print jobs`, `print cancel N` and `print default [PRINTER]` see to the rest.
//!
//! With `--out`, osctl asks the printer what it takes and draws the job itself, into a
//! file, as the printer would have been sent it.

use std::io::Write;
use std::path::PathBuf;
use std::time::Instant;

use bus_client::Client;
use pdfd::worker::{WORKER_MEMORY, Worker};
use print::client::Client as Remote;
use print::plan::Plan;
use printd::draw;
use protocol::db;
use protocol::print::{
    DEFAULT_KEY, DefaultPrinter, PrintJob, PrintJobs, PrintParams, PrintResult, PrintSides, PrintState,
    PrinterInfo, PrintersResult, SERVICE, method,
};
use serde_json::{Value, json};

#[derive(Debug, PartialEq)]
pub enum Print {
    Doc {
        params: PrintParams,
        /// Write the job here instead of printing it.
        out: Option<PathBuf>,
    },
    Jobs,
    Cancel(u64),
    /// Say which printer is the default, or make it this one, or none ("none").
    Default(Option<String>),
}

/// `osctl print ARGS...`.
pub fn parse(args: impl Iterator<Item = String>) -> Result<Print, String> {
    let args: Vec<String> = args.collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["jobs"] => return Ok(Print::Jobs),
        ["cancel", job] => {
            return job.parse().map(Print::Cancel).map_err(|_| format!("a job is a number, not {job}"));
        }
        ["default"] => return Ok(Print::Default(None)),
        ["default", printer] => return Ok(Print::Default(Some(printer.to_string()))),
        ["jobs" | "cancel" | "default", ..] => return Err(format!("wrong arguments for print {}", words[0])),
        _ => {}
    }
    let mut args = args.into_iter();
    let (mut doc, mut out, mut params) = (None, None, PrintParams::default());
    while let Some(arg) = args.next() {
        let Some(flag) = arg.strip_prefix("--") else {
            if doc.replace(arg).is_some() {
                return Err("print takes one document".into());
            }
            continue;
        };
        let value = args.next().ok_or(format!("--{flag} needs a value"))?;
        let number = || value.parse().map_err(|_| format!("--{flag} is a number, not {value}"));
        match flag {
            "printer" => params.printer = Some(value),
            "pages" => params.pages = Some(page_range(&value)?),
            "copies" => params.copies = Some(number()?),
            "media" => params.paper = Some(value),
            "dpi" => params.dpi = Some(number()?),
            "sides" => {
                params.sides = match value.as_str() {
                    "one" => PrintSides::One,
                    "long" => PrintSides::Long,
                    "short" => PrintSides::Short,
                    _ => return Err(format!("--sides is one, long or short, not {value}")),
                }
            }
            "color" => {
                params.color = match value.as_str() {
                    "yes" => Some(true),
                    "no" => Some(false),
                    _ => return Err(format!("--color is yes or no, not {value}")),
                }
            }
            "out" => out = Some(PathBuf::from(value)),
            other => return Err(format!("print has no --{other}")),
        }
    }
    params.doc = doc.ok_or("print needs a document")?;
    printd::wanted(&params).map_err(|e| e.message)?;
    Ok(Print::Doc { params, out })
}

/// "3" or "2-5".
fn page_range(s: &str) -> Result<(u32, u32), String> {
    let (first, last) = s.split_once('-').unwrap_or((s, s));
    match (first.parse(), last.parse()) {
        (Ok(a), Ok(b)) if a >= 1 && a <= b => Ok((a, b)),
        _ => Err(format!("--pages is a page or a range like 2-5, not {s}")),
    }
}

async fn call(bus: &Client, method: &str, params: Value) -> Result<Value, String> {
    bus.request(SERVICE, method, params).await.map_err(|e| e.to_string())
}

fn read<T: serde::de::DeserializeOwned>(v: Value) -> Result<T, String> {
    serde_json::from_value(v).map_err(|e| e.to_string())
}

pub async fn run(bus: &Client, what: Print, out: &mut impl Write) -> Result<(), String> {
    let said = match what {
        Print::Doc { params, out: Some(path) } => to_file(bus, params, path).await?,
        Print::Doc { params, out: None } => {
            let params = serde_json::to_value(params).map_err(|e| e.to_string())?;
            let PrintResult { job } = read(call(bus, method::PRINT, params).await?)?;
            follow(bus, job).await?
        }
        Print::Jobs => {
            let PrintJobs { jobs } = read(call(bus, method::JOBS, Value::Null).await?)?;
            let lines: Vec<String> =
                jobs.iter().map(|j| format!("{}  {}  {}", j.id, j.title, how(j))).collect();
            if lines.is_empty() { "no jobs".into() } else { lines.join("\n") }
        }
        Print::Cancel(job) => {
            call(bus, method::CANCEL, json!({"job": job})).await?;
            format!("cancelled job {job}")
        }
        Print::Default(None) => {
            let found = printers(bus).await?;
            match (found.printers.iter().find(|p| p.default), found.missing_default) {
                (Some(p), _) => format!("{}  {}", p.name, p.uri),
                (None, Some(p)) => format!("{}, which isn't on the network", p.name),
                (None, None) => "no default printer".into(),
            }
        }
        Print::Default(Some(printer)) => set_default(bus, &printer).await?,
    };
    writeln!(out, "{said}").map_err(|e| e.to_string())
}

/// How a job is, in words.
fn how(j: &PrintJob) -> String {
    let on = &j.printer_name;
    let how = match j.state {
        PrintState::Waiting => format!("waiting for {on}"),
        PrintState::Sending if j.pages == 0 => format!("starting on {on}"),
        PrintState::Sending => format!("sent {} of {} pages to {on}", j.sent, j.pages),
        PrintState::Printing => format!("printing on {on}"),
        PrintState::Cancelling => "cancelling".into(),
        PrintState::Done => format!("printed {} on {on}", pages(j.pages)),
        PrintState::Cancelled => "cancelled".into(),
        PrintState::Failed => format!("failed: {}", j.error.as_deref().unwrap_or("it didn't say why")),
    };
    match &j.problem {
        Some(p) => format!("{how} ({p})"),
        None => how,
    }
}

fn pages(n: u32) -> String {
    if n == 1 { "1 page".into() } else { format!("{n} pages") }
}

/// Follow job `id`, saying how it goes, to its end.
async fn follow(bus: &Client, id: u64) -> Result<String, String> {
    let mut stream =
        bus.request_stream(SERVICE, method::WATCH, Value::Null).await.map_err(|e| e.to_string())?;
    let mut told = String::new();
    while let Some(part) = stream.next().await {
        let PrintJobs { jobs } = read(part.map_err(|e| e.to_string())?)?;
        let job = jobs.into_iter().find(|j| j.id == id).ok_or(format!("job {id} is gone"))?;
        let now = format!("job {id}: {}", how(&job));
        match job.state {
            PrintState::Failed => return Err(now),
            s if s.over() => return Ok(now),
            _ if now != told => eprintln!("{now}"),
            _ => {}
        }
        told = now;
    }
    Err("printd went away".into())
}

async fn printers(bus: &Client) -> Result<PrintersResult, String> {
    read(call(bus, method::PRINTERS, Value::Null).await?)
}

/// The printer called `name`, or with that id.
async fn named(bus: &Client, name: &str) -> Result<PrinterInfo, String> {
    let found = printers(bus).await?.printers.into_iter();
    let mut matching = found.filter(|p| p.id == name || p.name.eq_ignore_ascii_case(name));
    matching.next().ok_or(format!("no printer called {name:?} answered; see osctl printers"))
}

/// Keep `printer` in the setting for the default one, as Settings does.
async fn set_default(bus: &Client, printer: &str) -> Result<String, String> {
    let chosen = match printer {
        "none" => None,
        name => Some(named(bus, name).await?),
    };
    let ask = |method: &'static str, params: Value| async move {
        bus.request(db::SERVICE, method, params).await.map_err(|e| e.to_string())
    };
    let query = json!({"type": "Setting", "where": {"key": DEFAULT_KEY}});
    let kept: db::DocsResult = read(ask(db::method::QUERY, query).await?)?;
    for old in kept.docs {
        ask(db::method::DELETE, json!({"id": old.id})).await?;
    }
    let Some(p) = chosen else { return Ok("no default printer is set".into()) };
    let value = DefaultPrinter { id: p.id, name: p.name.clone() };
    let data = json!({"key": DEFAULT_KEY, "value": value});
    ask(db::method::CREATE, json!({"type": "Setting", "data": data})).await?;
    Ok(format!("{} is the default printer", p.name))
}

/// Write the job for `params` to `path`.
async fn to_file(bus: &Client, params: PrintParams, path: PathBuf) -> Result<String, String> {
    let uri = match params.printer.as_deref() {
        Some(uri) if uri.contains("://") => uri.to_owned(),
        Some(name) => named(bus, name).await?.uri,
        None => return Err("--out needs --printer".into()),
    };
    // As this connection: osctl is a tool, and dbd decides what it may read.
    let blob =
        pdfd::fetch(bus, "conn", &params.doc, protocol::print::PRINTABLE).await.map_err(|e| e.message)?.blob;
    let program = std::env::current_exe().map_err(|e| e.to_string())?.with_file_name("pdf-worker");
    let mut worker = Worker::new(program, blob, WORKER_MEMORY);
    let drawing = move || {
        let wanted = printd::wanted(&params).map_err(|e| e.message)?;
        let printer = Remote::new(&uri)?.printer()?;
        let opened = draw::open(&mut worker)?;
        let range = draw::pages(params.pages, opened.pages)?;
        let count = range.clone().count() as u32;
        let plan = Plan::new(&printer, &wanted, opened.page_size(*range.start()).ok_or("no such page")?)?;
        let shade = if plan.gray { "grey" } else { "colour" };
        let (name, media, sides) = (&printer.name, &plan.media.name, plan.sides.keyword());
        eprintln!("{name}: {media} at {} dpi, {shade}, {sides}", plan.dpi);
        let named = |e: std::io::Error| format!("{}: {e}", path.display());
        let file = std::io::BufWriter::new(std::fs::File::create(&path).map_err(named)?);
        let mut began = Instant::now();
        let each = |page| {
            eprintln!("page {page}: {} ms", began.elapsed().as_millis());
            began = Instant::now();
        };
        draw::draw(&mut worker, &opened, &plan, range, file, || true, each)?.flush().map_err(named)?;
        Ok(format!("{}: {}", path.display(), pages(count)))
    };
    tokio::task::spawn_blocking(drawing).await.map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Result<Print, String> {
        parse(list.iter().map(|s| s.to_string()).collect::<Vec<_>>().into_iter())
    }

    #[test]
    fn print_takes_a_document_a_printer_and_how() {
        let doc = |doc: &str| PrintParams { doc: doc.into(), ..PrintParams::default() };
        assert_eq!(args(&["d1"]).unwrap(), Print::Doc { params: doc("d1"), out: None });
        let p = args(&[
            "--printer",
            "ipp://p/ipp/print",
            "d1",
            "--pages",
            "2-5",
            "--media",
            "iso_a4_210x297mm",
            "--sides",
            "long",
            "--color",
            "no",
            "--dpi",
            "300",
            "--copies",
            "2",
            "--out",
            "job.pwg",
        ])
        .unwrap();
        let params = PrintParams {
            printer: Some("ipp://p/ipp/print".into()),
            pages: Some((2, 5)),
            copies: Some(2),
            sides: PrintSides::Long,
            color: Some(false),
            paper: Some("iso_a4_210x297mm".into()),
            dpi: Some(300),
            ..doc("d1")
        };
        assert_eq!(p, Print::Doc { params, out: Some("job.pwg".into()) });
        assert_eq!(args(&["jobs"]).unwrap(), Print::Jobs);
        assert_eq!(args(&["cancel", "3"]).unwrap(), Print::Cancel(3));
        assert_eq!(args(&["default"]).unwrap(), Print::Default(None));
        assert_eq!(args(&["default", "My Laser"]).unwrap(), Print::Default(Some("My Laser".into())));
    }

    #[test]
    fn what_makes_no_sense_is_refused() {
        let with = |more: &[&str]| args(&[&["d1", "--printer", "ipp://p/"], more].concat());
        assert!(with(&[]).is_ok());
        assert!(args(&["cancel", "x"]).is_err() && args(&["jobs", "x"]).is_err());
        assert!(args(&["--printer", "ipp://p/"]).is_err(), "no document");
        for bad in [
            &["d2"][..],
            &["--pages", "0"],
            &["--pages", "5-2"],
            &["--media", "letter"],
            &["--sides", "both"],
            &["--color", "red"],
            &["--dpi", "fine"],
            &["--copies", "0"],
            &["--out"],
        ] {
            assert!(with(bad).is_err(), "{bad:?}");
        }
    }
}
