//! `html-worker`: turns one email's HTML into a simple HTML tree for maild,
//! sandboxed.
//!
//! maild starts it with the HTML on standard input and reads the tree, as
//! JSON, from standard output (see `maild::html`). It opens nothing itself:
//! its sandbox lets it open no files and make no sockets, as a user that owns
//! nothing, with a cap on its memory and its time.

use std::io::{Read, Write};

fn main() {
    let mut html = Vec::new();
    let limit = maild::html::MAX_HTML_BYTES as u64;
    if let Err(e) = std::io::stdin().take(limit).read_to_end(&mut html) {
        eprintln!("html-worker: {e}");
        std::process::exit(1);
    }
    // With what it left out (property and element names, kinds of value),
    // which maild tallies: the same tree, a little slower.
    let html = String::from_utf8_lossy(&html);
    let (doc, census) = simplehtml::normalize_census(&html, &simplehtml::Limits::default());
    let answer = maild::html::Answer { doc: &doc, dropped: census.dropped.into_keys().collect() };
    let out = std::io::stdout().lock();
    let mut out = std::io::BufWriter::new(out);
    if let Err(e) =
        serde_json::to_writer(&mut out, &answer).map_err(std::io::Error::from).and_then(|_| out.flush())
    {
        eprintln!("html-worker: {e}");
        std::process::exit(1);
    }
}
