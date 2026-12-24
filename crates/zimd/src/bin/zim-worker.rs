//! `zim-worker`: turns one ZIM article's HTML into a simple HTML tree for
//! zimd, sandboxed.
//!
//! zimd starts it with the HTML on standard input and reads the tree, as JSON,
//! from standard output (see `zimd::worker`). It opens nothing itself: its
//! sandbox lets it open no files and make no sockets, as a user that owns
//! nothing, with a cap on its memory and its time.

use std::io::{Read, Write};

fn main() {
    let mut html = Vec::new();
    if let Err(e) = std::io::stdin().take(zimd::worker::MAX_HTML_BYTES as u64).read_to_end(&mut html) {
        eprintln!("zim-worker: {e}");
        std::process::exit(1);
    }
    let doc = zimd::worker::work(&html);
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    if let Err(e) =
        serde_json::to_writer(&mut out, &doc).map_err(std::io::Error::from).and_then(|_| out.flush())
    {
        eprintln!("zim-worker: {e}");
        std::process::exit(1);
    }
}
