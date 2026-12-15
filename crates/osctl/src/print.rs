//! `osctl print DOC --printer URI`: print a stored PDF on an AirPrint or IPP
//! Everywhere printer. osctl reads the document from dbd and runs `pdf-worker`
//! itself, and sends each page as it's drawn. With `--out`, the job is written to a
//! file instead, as the printer would have been sent it.

use std::io::Write;
use std::path::PathBuf;
use std::time::Instant;

use bus_client::Client;
use pdfd::worker::{OpenFailure, Opened, WORKER_MEMORY, Worker};
use print::client::Client as Remote;
use print::pipe::pipe;
use print::plan::{Plan, Sides, Wanted};
use print::printer::Media;
use print::raster::Raster;

/// What to print, where and how.
#[derive(Debug, PartialEq)]
pub struct Print {
    pub doc: String,
    pub printer: String,
    /// The first and last page, from 1; all of them unless given.
    pub pages: Option<(u32, u32)>,
    pub wanted: Wanted,
    /// Write the job here instead of printing it.
    pub out: Option<PathBuf>,
}

/// `osctl print ARGS...`.
pub fn parse(mut args: impl Iterator<Item = String>) -> Result<Print, String> {
    let (mut doc, mut printer, mut pages, mut out) = (None, None, None, None);
    let mut wanted = Wanted::default();
    while let Some(arg) = args.next() {
        let Some(flag) = arg.strip_prefix("--") else {
            if doc.replace(arg).is_some() {
                return Err("print takes one document".into());
            }
            continue;
        };
        let value = args.next().ok_or(format!("--{flag} needs a value"))?;
        match flag {
            "printer" => printer = Some(value),
            "pages" => pages = Some(page_range(&value)?),
            "media" => {
                let media = Media::named(&value);
                wanted.media =
                    Some(media.ok_or(format!("--media is a name like iso_a4_210x297mm, not {value}"))?);
            }
            "dpi" => wanted.dpi = Some(value.parse().map_err(|_| format!("--dpi is a number, not {value}"))?),
            "sides" => {
                wanted.sides = match value.as_str() {
                    "one" => Sides::One,
                    "long" => Sides::LongEdge,
                    "short" => Sides::ShortEdge,
                    _ => return Err(format!("--sides is one, long or short, not {value}")),
                }
            }
            "color" => {
                wanted.color = match value.as_str() {
                    "yes" => Some(true),
                    "no" => Some(false),
                    _ => return Err(format!("--color is yes or no, not {value}")),
                }
            }
            "out" => out = Some(PathBuf::from(value)),
            other => return Err(format!("print has no --{other}")),
        }
    }
    Ok(Print {
        doc: doc.ok_or("print needs a document")?,
        printer: printer.ok_or("print needs --printer ipp://HOST/ipp/print")?,
        pages,
        wanted,
        out,
    })
}

/// "3" or "2-5".
fn page_range(s: &str) -> Result<(u32, u32), String> {
    let (first, last) = s.split_once('-').unwrap_or((s, s));
    match (first.parse(), last.parse()) {
        (Ok(a), Ok(b)) if a >= 1 && a <= b => Ok((a, b)),
        _ => Err(format!("--pages is a page or a range like 2-5, not {s}")),
    }
}

pub async fn run(bus: &Client, what: Print, out: &mut impl Write) -> Result<(), String> {
    // As this connection: osctl is a tool, and dbd decides what it may read.
    let blob = pdfd::fetch(bus, "conn", &what.doc).await.map_err(|e| e.message)?;
    let program = std::env::current_exe().map_err(|e| e.to_string())?.with_file_name("pdf-worker");
    let worker = Worker::new(program, blob, WORKER_MEMORY);
    let said =
        tokio::task::spawn_blocking(move || print(what, worker)).await.map_err(|e| e.to_string())??;
    writeln!(out, "{said}").map_err(|e| e.to_string())
}

/// Print, or write the job to a file: what to say about it.
fn print(what: Print, mut worker: Worker) -> Result<String, String> {
    let remote = Remote::new(&what.printer)?;
    let printer = remote.printer()?;
    if !printer.reasons.is_empty() {
        eprintln!("{} says: {}", printer.name, printer.reasons.join(", "));
    }
    let opened = worker.open().map_err(|e| match e {
        OpenFailure::Locked => "the document needs a password".to_owned(),
        OpenFailure::Unreadable(why) => why,
    })?;
    let (first, last) = what.pages.unwrap_or((1, opened.pages));
    if last > opened.pages {
        return Err(format!("it has {} pages", opened.pages));
    }
    let size = opened.page_size(first).ok_or("it has no such page")?;
    let plan = Plan::new(&printer, &what.wanted, size)?;
    eprintln!(
        "{}: {} at {} dpi, {}, {}",
        printer.name,
        plan.media.name,
        plan.dpi,
        if plan.gray { "grey" } else { "colour" },
        plan.sides.keyword()
    );
    let count = last - first + 1;
    let pages = if count == 1 { "1 page".to_owned() } else { format!("{count} pages") };
    if let Some(path) = what.out {
        let named = |e: std::io::Error| format!("{}: {e}", path.display());
        let file = std::io::BufWriter::new(std::fs::File::create(&path).map_err(named)?);
        draw(&mut worker, &opened, &plan, first, last, file)?.flush().map_err(named)?;
        return Ok(format!("{}: {pages}", path.display()));
    }
    let (writer, reader) = pipe();
    let sent_plan = plan.clone();
    let drawing = std::thread::spawn(move || {
        let writer = draw(&mut worker, &opened, &sent_plan, first, last, writer)?;
        writer.finish().map_err(|e| e.to_string())
    });
    let sent = remote.print(&plan, &printer, &what.doc, reader);
    let drawn = drawing.join().map_err(|_| "drawing the pages failed")?;
    match (drawn, sent) {
        (Ok(()), Ok(job)) => {
            if !job.ignored.is_empty() {
                eprintln!("{} ignored: {}", printer.name, job.ignored.join(", "));
            }
            let number = job.job.map_or(String::new(), |n| format!(" as job {n}"));
            Ok(format!("{} took {pages}{number}", printer.name))
        }
        // A printer that refuses a job stops reading it, so its reason is the real one;
        // a page that can't be drawn breaks the job off, and that is.
        (Err(e), Ok(_)) => Err(e),
        (Ok(()), Err(e)) => Err(e),
        (Err(drawing), Err(sending)) => Err(format!("{sending} ({drawing})")),
    }
}

/// Draw pages `first` to `last` (from 1) onto `out`, saying how each goes.
fn draw<W: Write>(
    worker: &mut Worker,
    opened: &Opened,
    plan: &Plan,
    first: u32,
    last: u32,
    out: W,
) -> Result<W, String> {
    let mut raster = Raster::new(out).map_err(|e| e.to_string())?;
    for (n, page) in (first..=last).enumerate() {
        let began = Instant::now();
        let size = opened.page_size(page).ok_or("it has no such page")?;
        let sheet = plan.sheet(n as u32, size);
        raster.page(&plan.header(&sheet, last - first + 1)).map_err(|e| e.to_string())?;
        worker.print(page - 1, &sheet, |row| raster.row(row)).map_err(|e| format!("page {page}: {e}"))?;
        eprintln!("page {page} of {}: {} ms", opened.pages, began.elapsed().as_millis());
    }
    raster.finish().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Result<Print, String> {
        parse(list.iter().map(|s| s.to_string()).collect::<Vec<_>>().into_iter())
    }

    #[test]
    fn print_takes_a_document_a_printer_and_how() {
        let p = args(&["d1", "--printer", "ipp://p/ipp/print"]).unwrap();
        assert_eq!((p.doc.as_str(), p.pages, p.wanted), ("d1", None, Wanted::default()));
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
            "--out",
            "job.pwg",
        ])
        .unwrap();
        assert_eq!((p.pages, p.out), (Some((2, 5)), Some("job.pwg".into())));
        let media = Media::named("iso_a4_210x297mm");
        assert_eq!(p.wanted, Wanted { media, dpi: Some(300), sides: Sides::LongEdge, color: Some(false) });
    }

    #[test]
    fn what_makes_no_sense_is_refused() {
        let with = |more: &[&str]| args(&[&["d1", "--printer", "ipp://p/"], more].concat());
        assert!(with(&[]).is_ok());
        assert!(args(&["d1"]).is_err(), "no printer");
        assert!(args(&["--printer", "ipp://p/"]).is_err(), "no document");
        for bad in [
            &["d2"][..],
            &["--pages", "0"],
            &["--pages", "5-2"],
            &["--media", "letter"],
            &["--sides", "both"],
            &["--color", "red"],
            &["--dpi", "fine"],
            &["--copies", "2"],
            &["--out"],
        ] {
            assert!(with(bad).is_err(), "{bad:?}");
        }
    }
}
