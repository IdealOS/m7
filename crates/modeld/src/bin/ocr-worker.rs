//! `ocr-worker --models DIR [--threads N] [--dpi N --read PDF PAGE...]`: reads the words
//! on one PDF's pages for modeld, sandboxed (see `modeld::ocr`).
//!
//! With `--read`, it reads PAGEs of the PDF file itself and prints each one's
//! text and how long it took, for trying it on a device by hand.
//!
//! modeld starts it with one end of a socket pair as its standard input, and sends
//! the PDF as a descriptor with the pages to read. Its sandbox lets it read only
//! the models in DIR, as a user that owns nothing, with no network and a cap on
//! its memory. It answers each page, then exits.

use std::os::fd::FromRawFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

const USAGE: &str = "usage: ocr-worker --models DIR [--threads N] [--dpi N --read PDF PAGE...]";

fn main() {
    let mut models: Option<PathBuf> = None;
    let mut threads = 2;
    let mut dpi = modeld::ocr::DPI;
    let mut read: Option<(PathBuf, Vec<u32>)> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match (arg.as_str(), args.next()) {
            ("--models", Some(dir)) => models = Some(dir.into()),
            ("--threads", Some(n)) => threads = n.parse().unwrap_or(threads),
            ("--dpi", Some(n)) => dpi = n.parse().unwrap_or(dpi),
            ("--read", Some(pdf)) => {
                let pages = args.by_ref().map_while(|p| p.parse().ok()).collect();
                read = Some((pdf.into(), pages));
            }
            _ => {
                eprintln!("{USAGE}");
                std::process::exit(2);
            }
        }
    }
    let Some(models) = models else {
        eprintln!("{USAGE}");
        std::process::exit(2);
    };
    // rten sizes its pool from this when it first runs a model. SAFETY: nothing
    // else runs yet, so nothing reads the environment while it's set.
    unsafe { std::env::set_var("RTEN_NUM_THREADS", threads.max(1).to_string()) };
    if let Some((pdf, pages)) = read {
        if let Err(e) = modeld::ocr::read_file(&pdf, &pages, &models, threads, dpi) {
            eprintln!("ocr-worker: {e}");
            std::process::exit(1);
        }
        return;
    }
    // SAFETY: modeld made standard input a socket for this process alone.
    let sock = unsafe { UnixStream::from_raw_fd(0) };
    if let Err(e) = modeld::ocr::serve(&sock, &models, threads) {
        eprintln!("ocr-worker: {e}");
        std::process::exit(1);
    }
}
