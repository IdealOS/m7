//! `feed-worker`: reads one fetched feed for feedd, sandboxed.
//!
//! feedd starts it with the feed's URL on the first line of standard input and
//! the feed's bytes after it, and reads `{"ok": …}` or `{"error": …}` back as
//! JSON (see `feedd::worker`). It opens nothing itself: its sandbox lets it
//! open no files and make no sockets, as a user that owns nothing, with a cap
//! on its memory and its time.

use std::io::{BufRead, Read, Write};

use feedd::worker::{self, Answer};

fn main() {
    let stdin = std::io::stdin();
    let mut input = stdin.lock().take(worker::MAX_FEED_BYTES as u64 + 4097);
    let mut url = String::new();
    let mut xml = Vec::new();
    if let Err(e) = (&mut input).take(4097).read_line(&mut url).and_then(|_| input.read_to_end(&mut xml)) {
        eprintln!("feed-worker: {e}");
        std::process::exit(1);
    }
    let answer = worker::work(url.trim(), &xml);
    let failed = answer.is_err();
    let answer = match answer {
        Ok(p) => Answer::Ok(p),
        Err(why) => Answer::Error(why),
    };
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    if let Err(e) =
        serde_json::to_writer(&mut out, &answer).map_err(std::io::Error::from).and_then(|_| out.flush())
    {
        eprintln!("feed-worker: {e}");
        std::process::exit(1);
    }
    std::process::exit(i32::from(failed) * 3);
}
