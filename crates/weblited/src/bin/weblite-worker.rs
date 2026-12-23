//! `weblite-worker`: reads one web page, or draws one SVG picture, for weblited, sandboxed.
//!
//! weblited starts it with a [`weblited::worker::Job`] and the page on standard
//! input, and reads its [`weblited::worker::Answer`] from standard output. It
//! opens nothing itself: its sandbox lets it open no files and make no
//! sockets, as a user that owns nothing, with a cap on its memory and time.

use std::io::{Read, Write};

use weblited::worker::{Answer, MAX_INPUT_BYTES, parse_input, work};

fn run() -> std::io::Result<()> {
    let mut input = Vec::new();
    std::io::stdin().take(MAX_INPUT_BYTES as u64).read_to_end(&mut input)?;
    let (job, body) = parse_input(&input).map_err(std::io::Error::other)?;
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    match work(&job, body) {
        Answer::Picture(png) => out.write_all(&png)?,
        answer => serde_json::to_writer(&mut out, &answer)?,
    }
    out.flush()
}

fn main() {
    if let Err(e) = run() {
        eprintln!("weblite-worker: {e}");
        std::process::exit(1);
    }
}
