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
    let doc = simplehtml::normalize(&String::from_utf8_lossy(&html));
    let out = std::io::stdout().lock();
    let mut out = std::io::BufWriter::new(out);
    if let Err(e) =
        serde_json::to_writer(&mut out, &doc).map_err(std::io::Error::from).and_then(|_| out.flush())
    {
        eprintln!("html-worker: {e}");
        std::process::exit(1);
    }
}
