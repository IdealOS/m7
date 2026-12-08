//! The real feed worker, run as feedd runs it (without the sandbox, which
//! needs root to change user).

use std::path::Path;

fn run(xml: &[u8]) -> Result<feedd::worker::Parsed, String> {
    let worker = Path::new(env!("CARGO_BIN_EXE_feed-worker"));
    feedd::worker::run_with(worker, "https://tram.example/feed.xml", xml, false)
}

#[test]
fn the_worker_reads_a_feed() {
    let p = run(b"<rss><channel><title>T</title><item><guid>1</guid><description>&lt;p&gt;Hi&lt;/p&gt;</description></item></channel></rss>").unwrap();
    assert_eq!(p.title, "T");
    assert_eq!(p.items[0].summary, "Hi");
    assert!(p.items[0].html_tree.is_some());
}

#[test]
fn the_worker_says_why_a_feed_isnt_one() {
    assert_eq!(run(b"just words"), Err("not an RSS feed".into()));
    assert_eq!(
        run(b"<html><body>a web page</body></html>"),
        Err("a web page that names no feed (not an RSS feed)".into())
    );
}
