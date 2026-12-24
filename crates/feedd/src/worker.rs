//! Turning a fetched feed into items, in a sandbox.
//!
//! A feed is a stranger's XML with a stranger's HTML inside, so feedd never
//! parses it itself. `feed-worker`, a separate program, does ([`work`]) in the
//! tightest sandbox: its own user, no network, nowhere to write, capped memory,
//! killed after [`WORKER_TIME`]. What it says back is checked like anything
//! untrusted ([`checked`]): every tree must be valid and small enough to keep,
//! every string within its bounds.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{atom, date, discover, jsonfeed, opml, rss};

/// The most feed the worker reads.
pub const MAX_FEED_BYTES: usize = 8 * 1024 * 1024;
/// The largest tree kept on an item, as JSON: the item's document must stay
/// under the database's 1 MB.
pub const MAX_DOC_BYTES: usize = 512 * 1024;
/// The most the worker may answer.
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024 * 1024;
/// The longest summary.
pub const MAX_SUMMARY: usize = 300;
/// The address space the worker may use.
pub const WORKER_MEMORY: u64 = 512 * 1024 * 1024;
/// How long one feed may take.
pub const WORKER_TIME: Duration = Duration::from_secs(15);
/// The Unix user the worker runs as, when feedd runs as root: it owns nothing.
pub const WORKER_USER: u32 = 61_010;

/// A feed, read.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Parsed {
    pub title: String,
    pub link: String,
    pub description: String,
    pub items: Vec<Item>,
    /// When what was fetched is a web page rather than a feed: the feeds it
    /// names, absolute, best first (and no items).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub discovered: Vec<String>,
    /// When what was read is an item's own web page ([`ARTICLE`]): its main
    /// article, as a simple HTML tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub article: Option<Value>,
    /// When what was fetched is an OPML subscription list: the feeds it names
    /// (and no items).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subscriptions: Vec<opml::Subscription>,
}

/// One item, as a FeedItem keeps it (less `feed` and `read`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub key: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub link: String,
    #[serde(default)]
    pub author: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<i64>,
    #[serde(default)]
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html_tree: Option<Value>,
}

/// What starts the URL the worker is given when it's to read an item's own
/// web page for its main article (reader mode), rather than a feed.
pub const ARTICLE: &str = "article ";

/// The most elements of a page reader mode looks at.
const ARTICLE_ELEMENTS: usize = 20_000;

/// An item's own web page `html`, fetched from `url`, reduced to its main
/// article (as Firefox's Reader View does) and made a simple HTML tree.
pub fn article(url: &str, html: &[u8]) -> Result<Parsed, String> {
    if !discover::looks_like_html(html) {
        return Err("not a web page".into());
    }
    let text = String::from_utf8_lossy(html);
    let cfg =
        dom_smoothie::Config { max_elements_to_parse: ARTICLE_ELEMENTS, ..dom_smoothie::Config::default() };
    let mut reader = dom_smoothie::Readability::new(text.as_ref(), Some(url), Some(cfg))
        .map_err(|e| format!("reader mode: {e}"))?;
    let found = reader.parse().map_err(|e| format!("no article found: {e}"))?;
    if found.text_content.trim().len() < 200 {
        return Err("no article found: too little text".into());
    }
    let doc = simplehtml::normalize_at(&found.content, Some(url), &simplehtml::Limits::default());
    Ok(Parsed { title: plain(&found.title), article: serde_json::to_value(&doc).ok(), ..Parsed::default() })
}

/// How the worker's error for a web page with no feed in it starts.
pub const NAMES_NO_FEED: &str = "a web page that names no feed";

/// The kinds of feed there are, by how they start.
fn read(bytes: &[u8]) -> Result<rss::Channel, String> {
    let start = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let start = &start[start.iter().position(|b| !b.is_ascii_whitespace()).unwrap_or(start.len())..];
    if start.first() == Some(&b'{') {
        return jsonfeed::parse(start);
    }
    match rss::parse(bytes) {
        Ok(c) => Ok(c),
        Err(rss_why) => atom::parse(bytes).map_err(|_| rss_why),
    }
}

/// What the worker does: `xml`, fetched from `url`, read as RSS, Atom or JSON
/// Feed, each item's HTML turned into a simple HTML tree with its links
/// resolved against `url`. A web page instead gives the feeds it names.
pub fn work(url: &str, xml: &[u8]) -> Result<Parsed, String> {
    if let Some(page) = url.strip_prefix(ARTICLE) {
        return article(page, xml);
    }
    let base = simplehtml::url::Base::parse(url);
    if opml::is_opml(xml) {
        return Ok(Parsed { subscriptions: opml::parse(xml)?, ..Parsed::default() });
    }
    let channel = match read(xml) {
        Ok(c) => c,
        Err(why) if discover::looks_like_html(xml) => {
            let found: Vec<String> = discover::feeds(xml)
                .iter()
                .filter_map(|h| {
                    if simplehtml::url::Base::parse(h).is_some() {
                        Some(h.clone())
                    } else {
                        base.as_ref().and_then(|b| b.join(h))
                    }
                })
                .filter(|h| h.len() <= rss::MAX_URL)
                .collect();
            if found.is_empty() {
                return Err(format!("{NAMES_NO_FEED} ({why})"));
            }
            return Ok(Parsed { discovered: found, ..Parsed::default() });
        }
        Err(why) => return Err(why),
    };
    let absolute = |link: &str| -> String {
        let link = link.trim();
        if link.is_empty() {
            return String::new();
        }
        if simplehtml::url::Base::parse(link).is_some() {
            return link.to_string();
        }
        base.as_ref().and_then(|b| b.join(link)).unwrap_or_default()
    };
    let items = channel
        .items
        .into_iter()
        .map(|it| {
            let link = absolute(&it.link);
            let key = [&it.guid, &it.link]
                .into_iter()
                .map(|s| s.trim())
                .find(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{}\n{}", it.title.trim(), it.date.trim()));
            let html = if it.content.trim().is_empty() { &it.description } else { &it.content };
            let html = with_enclosures(html, &it.enclosures);
            let (summary, html_tree) = if html.trim().is_empty() {
                (String::new(), None)
            } else {
                let doc = simplehtml::normalize_at(&html, Some(url), &simplehtml::Limits::default());
                (summary(&doc), serde_json::to_value(&doc).ok())
            };
            Item {
                key,
                title: plain(&it.title),
                link,
                author: plain(&it.author),
                date: date::parse(&it.date),
                summary,
                html_tree,
            }
        })
        .collect();
    Ok(Parsed {
        title: plain(&channel.title),
        link: absolute(&channel.link),
        description: plain(&channel.description),
        items,
        ..Parsed::default()
    })
}

/// An item's HTML with its enclosures added after it, as HTML the normalizer
/// turns into cards that link to them (audio, video) or pictures (images).
/// One the HTML already names is left out.
fn with_enclosures(html: &str, enclosures: &[rss::Enclosure]) -> String {
    let mut out = html.to_string();
    for e in enclosures {
        if e.url.is_empty() || html.contains(&e.url) {
            continue;
        }
        let url = e.url.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
        let mime = e.mime.to_ascii_lowercase();
        let tag = if mime.starts_with("image/") {
            format!("<p><img src=\"{url}\" alt=\"\"></p>")
        } else if mime.starts_with("video/") {
            format!("<p><video src=\"{url}\"></video></p>")
        } else if mime.starts_with("audio/") || url.ends_with(".mp3") || url.ends_with(".m4a") {
            format!("<p><audio src=\"{url}\"></audio></p>")
        } else {
            continue;
        };
        out.push_str(&tag);
    }
    out
}

/// A title as text. Some feeds put HTML in titles; its tags are dropped.
fn plain(s: &str) -> String {
    if !s.contains('<') {
        return collapse(s);
    }
    summary_of(&simplehtml::normalize(s), usize::MAX)
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The start of `doc`'s text, for a list.
fn summary(doc: &simplehtml::Doc) -> String {
    summary_of(doc, MAX_SUMMARY)
}

fn summary_of(doc: &simplehtml::Doc, max: usize) -> String {
    let mut out = String::new();
    for node in &doc.nodes {
        if let simplehtml::Kind::Text(t) = &node.kind {
            out.push(' ');
            out.push_str(t);
            if out.len() > max.saturating_mul(2) {
                break;
            }
        }
    }
    let out = collapse(&out);
    if out.chars().count() <= max {
        return out;
    }
    let cut: String = out.chars().take(max).collect();
    let cut = match cut.rfind(' ') {
        Some(i) if i > max / 2 => cut[..i].to_string(),
        _ => cut,
    };
    format!("{}…", cut.trim_end())
}

/// The sandbox the worker at `program` runs in: the tightest, a helper's (no
/// network, nowhere to write, nothing to read but the system's programs and
/// libraries, its own user when started by root), with capped memory, open
/// files and core dumps. `tests/sandbox.rs` probes it.
pub fn sandbox_spec(program: &Path) -> sandbox::Spec {
    use sandbox::{Limit, Spec};
    let limits = vec![
        (Limit::Memory, WORKER_MEMORY),
        (Limit::FileSize, 0),
        (Limit::OpenFiles, 16),
        (Limit::CoreSize, 0),
    ];
    Spec::for_helper(program, WORKER_USER, limits)
}

/// Run `program`, the worker, on `xml` fetched from `url`, and check what it
/// says. It's sandboxed unless `IDEALOS_NO_SANDBOX` is set.
pub fn run(program: &Path, url: &str, xml: &[u8]) -> Result<Parsed, String> {
    run_with(program, url, xml, std::env::var_os("IDEALOS_NO_SANDBOX").is_none())
}

/// [`run`], sandboxed or not.
pub fn run_with(program: &Path, url: &str, xml: &[u8], sandboxed: bool) -> Result<Parsed, String> {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).current_dir("/");
    if sandboxed {
        let sb = sandbox::Sandbox::prepare(&sandbox_spec(program)).map_err(|e| e.to_string())?;
        use std::os::unix::process::CommandExt;
        // SAFETY: enter only makes system calls, between fork and exec.
        unsafe { cmd.pre_exec(move || sb.enter()) };
    }
    let mut child = cmd.spawn().map_err(|e| format!("couldn't start the feed worker: {e}"))?;
    let mut stdin = child.stdin.take().expect("piped");
    let mut input = url.replace(['\n', '\r'], "").into_bytes();
    input.push(b'\n');
    input.extend_from_slice(&xml[..xml.len().min(MAX_FEED_BYTES)]);
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let mut stdout = child.stdout.take().expect("piped");
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let r = (&mut stdout).take(MAX_OUTPUT_BYTES as u64 + 1).read_to_end(&mut out);
        r.map(|_| out)
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < WORKER_TIME => std::thread::sleep(Duration::from_millis(5)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("reading it took over {} s", WORKER_TIME.as_secs()));
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    let _ = writer.join();
    let out = reader.join().map_err(|_| "the feed worker's reader failed")?.map_err(|e| e.to_string())?;
    if !status.success() {
        // The worker writes why on a failed parse, as JSON {"error": ...}.
        if let Ok(Answer::Error(why)) = serde_json::from_slice::<Answer>(&out) {
            return Err(cut(&why, 200));
        }
        return Err(format!("the feed worker failed ({status})"));
    }
    if out.len() > MAX_OUTPUT_BYTES {
        return Err("the feed was too big to read".into());
    }
    checked(&out)
}

/// What the worker writes.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Answer {
    Ok(Parsed),
    Error(String),
}

/// The worker's answer, with everything in it within bounds: trees valid
/// (one too big is dropped, the item keeps its summary), strings cut.
pub fn checked(out: &[u8]) -> Result<Parsed, String> {
    let Answer::Ok(mut p) =
        serde_json::from_slice(out).map_err(|e| format!("the feed worker said nonsense: {e}"))?
    else {
        return Err("the feed worker said nonsense".into());
    };
    p.title = cut(&p.title, rss::MAX_SHORT);
    p.link = cut(&p.link, rss::MAX_URL);
    p.description = cut(&p.description, 10 * rss::MAX_SHORT);
    p.items.truncate(rss::MAX_ITEMS);
    p.discovered.truncate(discover::MAX_FOUND);
    p.discovered.retain(|u| u.len() <= rss::MAX_URL && simplehtml::url::Base::parse(u).is_some());
    p.items.retain(|i| !i.key.trim().is_empty());
    if let Some(tree) = p.article.take() {
        p.article = kept(tree);
    }
    p.subscriptions.truncate(opml::MAX_SUBSCRIPTIONS);
    p.subscriptions.retain(|s| {
        s.url.len() <= rss::MAX_URL
            && crate::engine::is_web(&s.url)
            && simplehtml::url::Base::parse(&s.url).is_some()
    });
    for s in &mut p.subscriptions {
        s.title = cut(&s.title, rss::MAX_SHORT);
    }
    for it in &mut p.items {
        it.key = cut(&it.key, rss::MAX_URL);
        it.title = cut(&it.title, rss::MAX_SHORT);
        it.link = cut(&it.link, rss::MAX_URL);
        it.author = cut(&it.author, rss::MAX_SHORT);
        it.summary = cut(&it.summary, 2000);
        if let Some(tree) = it.html_tree.take() {
            it.html_tree = kept(tree);
        }
    }
    Ok(p)
}

/// `tree` if it's a valid simple HTML tree small enough to keep.
fn kept(tree: Value) -> Option<Value> {
    let doc: simplehtml::Doc = serde_json::from_value(tree).ok()?;
    doc.validate(&simplehtml::Limits::default()).ok()?;
    let json = serde_json::to_vec(&doc).ok()?;
    if json.len() > MAX_DOC_BYTES {
        return None;
    }
    serde_json::from_slice(&json).ok()
}

fn cut(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FEED: &[u8] = br#"<rss version="2.0" xmlns:content="http://purl.org/rss/1.0/modules/content/"><channel>
<title>Tram <i>Notes</i></title><link>/</link><description>Rides</description>
<item><title>Line 7</title><link>/line-7</link><guid>g7</guid><pubDate>Mon, 07 Dec 2026 10:00:00 GMT</pubDate>
<content:encoded><![CDATA[<p>Read <a href="more.html">more</a> <img src="/i/7.png" alt="tram"></p>]]></content:encoded></item>
<item><title>No guid</title><link>https://elsewhere.example/x</link><description>Plain words.</description></item>
<item><title>Nothing else</title><pubDate>bad date</pubDate></item>
</channel></rss>"#;

    #[test]
    fn items_get_keys_absolute_links_and_trees() {
        let p = work("https://tram.example/blog/feed.xml", FEED).unwrap();
        assert_eq!(p.title, "Tram Notes");
        assert_eq!(p.link, "https://tram.example/");
        let a = &p.items[0];
        assert_eq!((a.key.as_str(), a.link.as_str()), ("g7", "https://tram.example/line-7"));
        assert_eq!(a.date, Some(1_796_637_600_000));
        assert_eq!(a.summary, "Read more");
        let doc: simplehtml::Doc = serde_json::from_value(a.html_tree.clone().unwrap()).unwrap();
        assert_eq!(doc.links, ["https://tram.example/blog/more.html"]);
        let srcs: Vec<_> = doc
            .nodes
            .iter()
            .filter_map(|n| match &n.kind {
                simplehtml::Kind::Image(i) => Some(i.src.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(srcs, [simplehtml::ImageSrc::Remote("https://tram.example/i/7.png".into())]);
        let b = &p.items[1];
        assert_eq!((b.key.as_str(), b.summary.as_str()), ("https://elsewhere.example/x", "Plain words."));
        let c = &p.items[2];
        assert_eq!((c.key.as_str(), c.date, c.html_tree.is_none()), ("Nothing else\nbad date", None, true));
    }

    #[test]
    fn enclosures_become_cards_and_pictures() {
        let xml = br#"<rss><channel><item><guid>1</guid><description>Episode one</description>
<enclosure url="https://pod.example/1.mp3" type="audio/mpeg" length="9"/>
<enclosure url="https://pod.example/1.jpg" type="image/jpeg"/></item></channel></rss>"#;
        let p = work("https://pod.example/feed", xml).unwrap();
        let doc: simplehtml::Doc = serde_json::from_value(p.items[0].html_tree.clone().unwrap()).unwrap();
        let card = doc.nodes.iter().find_map(|n| match &n.kind {
            simplehtml::Kind::Placeholder(l) => {
                Some((l.clone(), n.link.map(|i| doc.links[i as usize].clone())))
            }
            _ => None,
        });
        assert_eq!(card, Some(("Audio from pod.example".into(), Some("https://pod.example/1.mp3".into()))));
        assert!(doc.nodes.iter().any(|n| matches!(&n.kind,
            simplehtml::Kind::Image(i) if i.src == simplehtml::ImageSrc::Remote("https://pod.example/1.jpg".into()))));
        assert_eq!(p.items[0].summary, "Episode one");
    }

    #[test]
    fn summaries_are_cut_at_a_word() {
        let html = format!("<p>{}</p>", "word ".repeat(200));
        let s = summary(&simplehtml::normalize(&html));
        assert!(s.ends_with("word…") && s.chars().count() <= MAX_SUMMARY + 1, "{s}");
    }

    #[test]
    fn the_workers_answer_is_checked() {
        let good =
            serde_json::to_vec(&Answer::Ok(work("https://tram.example/feed.xml", FEED).unwrap())).unwrap();
        let p = checked(&good).unwrap();
        assert_eq!(p.items.len(), 3);
        assert!(p.items[0].html_tree.is_some());
        // A bad tree is dropped; an empty key drops the item; long strings are cut.
        let evil = serde_json::json!({"ok": {"title": "x".repeat(5000), "link": "", "description": "", "items": [
            {"key": "a", "htmlTree": {"version": 1}},
            {"key": "  ", "title": "gone"},
            {"key": "b", "title": "é".repeat(2000)}
        ]}});
        let p = checked(evil.to_string().as_bytes()).unwrap();
        assert_eq!(p.title.len(), rss::MAX_SHORT);
        assert_eq!(p.items.len(), 2);
        assert!(p.items[0].html_tree.is_none());
        assert!(p.items[1].title.len() <= rss::MAX_SHORT);
        assert!(checked(b"not json").is_err());
        assert!(checked(br#"{"error": "nope"}"#).is_err());
    }
}
