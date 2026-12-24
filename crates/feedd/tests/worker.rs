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

#[test]
fn the_worker_finds_an_items_article() {
    let worker = Path::new(env!("CARGO_BIN_EXE_feed-worker"));
    let words = "<p>The tram crossed the river at dawn, its bell ringing over the water as the city woke, and riders watched the mist lift off the old docks.</p>".repeat(5);
    let page = format!(
        "<html><body><nav><a href='/'>Home</a></nav><article><h1>Dawn</h1>{words}</article><footer>Privacy</footer></body></html>"
    );
    let url = format!("{}https://tram.example/dawn", feedd::worker::ARTICLE);
    let p = feedd::worker::run_with(worker, &url, page.as_bytes(), false).unwrap();
    let doc: simplehtml::Doc = serde_json::from_value(p.article.unwrap()).unwrap();
    let text: String = doc
        .nodes
        .iter()
        .filter_map(|n| match &n.kind {
            simplehtml::Kind::Text(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    assert!(text.contains("old docks") && !text.contains("Privacy"), "{text}");
    let none = feedd::worker::run_with(worker, &url, b"<html><body><p>Hi.</p></body></html>", false);
    assert!(none.is_err());
}

#[test]
fn the_worker_reads_a_subscription_list() {
    let p = run(br#"<opml version="2.0"><body><outline text="Go" xmlUrl="https://go.dev/blog/feed.atom"/>
<outline text="Nope" xmlUrl="file:///etc/passwd"/></body></opml>"#)
    .unwrap();
    assert!(p.items.is_empty());
    let subs: Vec<_> = p.subscriptions.iter().map(|s| (s.url.as_str(), s.title.as_str())).collect();
    assert_eq!(subs, [("https://go.dev/blog/feed.atom", "Go")]);
    assert!(run(b"<opml><body/></opml>").is_err());
}
