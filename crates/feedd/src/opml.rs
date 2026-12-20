//! OPML subscription lists, as other feed readers import and export them: an
//! `<opml>` whose `<outline>`s name feeds in their `xmlUrl` (folders are
//! outlines holding outlines, and are flattened here).
//!
//! It runs in the feed worker, never in feedd itself. Writing one
//! ([`write`]) is plain text built from feedd's own documents.

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::rss::{MAX_SHORT, MAX_URL};

/// The most subscriptions read from one list.
pub const MAX_SUBSCRIPTIONS: usize = 2000;
/// The deepest the outlines may nest.
const MAX_DEPTH: usize = 64;

/// One feed a list names.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Subscription {
    pub url: String,
    #[serde(default)]
    pub title: String,
}

/// Whether `xml` is an OPML document: its root element is `<opml>`.
pub fn is_opml(xml: &[u8]) -> bool {
    let mut reader = Reader::from_reader(xml);
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e) | Event::Empty(e)) => {
                return e.local_name().as_ref().eq_ignore_ascii_case(b"opml");
            }
            Ok(Event::Eof) | Err(_) => return false,
            _ => {}
        }
        buf.clear();
    }
}

/// The feeds `xml`, an OPML list, names: web addresses only, each once, in
/// order. Errs if it isn't OPML, or names no feed.
pub fn parse(xml: &[u8]) -> Result<Vec<Subscription>, String> {
    if !is_opml(xml) {
        return Err("not an OPML subscription list".into());
    }
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().check_end_names = false;
    let mut buf = Vec::new();
    let mut depth = 0usize;
    let mut out: Vec<Subscription> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    loop {
        let event = match reader.read_event_into(&mut buf) {
            Ok(e) => e,
            // What came before a break is kept, as with feeds.
            Err(e) => {
                log::debug!("opml: stopped at {}: {e}", reader.buffer_position());
                break;
            }
        };
        match event {
            Event::Start(e) => {
                depth += 1;
                if depth > MAX_DEPTH {
                    break;
                }
                outline(&e, reader.decoder(), &mut out, &mut seen);
            }
            Event::Empty(e) => outline(&e, reader.decoder(), &mut out, &mut seen),
            Event::End(_) => depth = depth.saturating_sub(1),
            Event::Eof => break,
            _ => {}
        }
        if out.len() >= MAX_SUBSCRIPTIONS {
            break;
        }
        buf.clear();
    }
    if out.is_empty() {
        return Err("an OPML list that names no feeds".into());
    }
    Ok(out)
}

/// An `<outline>` with an `xmlUrl`, added to `out` if it's a web address not
/// seen before.
fn outline(
    e: &BytesStart,
    decoder: quick_xml::encoding::Decoder,
    out: &mut Vec<Subscription>,
    seen: &mut std::collections::HashSet<String>,
) {
    if !e.local_name().as_ref().eq_ignore_ascii_case(b"outline") {
        return;
    }
    let mut url = String::new();
    let mut title = String::new();
    let mut text = String::new();
    for a in e.attributes().flatten() {
        let key = a.key.local_name();
        let value = || {
            a.decoded_and_normalized_value(quick_xml::XmlVersion::default(), decoder)
                .map(|v| v.into_owned())
                .unwrap_or_else(|_| String::from_utf8_lossy(&a.value).into_owned())
        };
        match key.as_ref() {
            k if k.eq_ignore_ascii_case(b"xmlUrl") => url = value(),
            b"title" => title = value(),
            b"text" => text = value(),
            _ => {}
        }
    }
    let url = url.trim();
    let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    if url.is_empty()
        || url.len() > MAX_URL
        || !(lower.starts_with("https://") || lower.starts_with("http://"))
        || simplehtml::url::Base::parse(url).is_none()
    {
        return;
    }
    let key = url.to_ascii_lowercase();
    if !seen.insert(key) {
        return;
    }
    let title = if title.trim().is_empty() { text } else { title };
    let title: String = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut end = title.len().min(MAX_SHORT);
    while !title.is_char_boundary(end) {
        end -= 1;
    }
    out.push(Subscription { url: url.to_string(), title: title[..end].to_string() });
}

/// `subs` as an OPML 2.0 list titled `title`.
pub fn write(title: &str, subs: &[Subscription]) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<opml version=\"2.0\">\n");
    out.push_str(&format!("  <head><title>{}</title></head>\n  <body>\n", escape(title)));
    for s in subs {
        let name = if s.title.is_empty() { &s.url } else { &s.title };
        out.push_str(&format!(
            "    <outline type=\"rss\" text=\"{0}\" title=\"{0}\" xmlUrl=\"{1}\"/>\n",
            escape(name),
            escape(&s.url)
        ));
    }
    out.push_str("  </body>\n</opml>\n");
    out
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' | '\r' | '\t' => out.push(' '),
            c if (c as u32) < 0x20 => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<opml version="2.0"><head><title>My feeds</title></head><body>
  <outline text="Tram Notes" type="rss" xmlUrl="https://tram.example/feed.xml" htmlUrl="https://tram.example/"/>
  <outline text="News" title="News">
    <outline text="Go" title="The Go Blog" type="rss" xmlUrl="https://go.dev/blog/feed.atom"/>
    <outline text="dup" xmlUrl="HTTPS://tram.example/feed.xml"/>
    <outline text="Insecure &amp; old" xmlUrl="http://old.example/rss"/>
  </outline>
  <outline text="Local" xmlUrl="file:///etc/passwd"/>
  <outline text="Script" xmlUrl="javascript:alert(1)"/>
  <outline text="No address"/>
</body></opml>"#;

    #[test]
    fn reads_feeds_from_folders_once_each() {
        let subs = parse(LIST.as_bytes()).unwrap();
        let got: Vec<(&str, &str)> = subs.iter().map(|s| (s.url.as_str(), s.title.as_str())).collect();
        assert_eq!(
            got,
            [
                ("https://tram.example/feed.xml", "Tram Notes"),
                ("https://go.dev/blog/feed.atom", "The Go Blog"),
                ("http://old.example/rss", "Insecure & old"),
            ]
        );
    }

    #[test]
    fn what_isnt_opml_is_refused() {
        assert!(!is_opml(b"<rss><channel/></rss>"));
        assert!(parse(b"<rss><channel/></rss>").is_err());
        assert!(parse(b"not xml at all").is_err());
        assert!(parse(b"<opml><body><outline text='x'/></body></opml>").is_err());
        assert!(is_opml(b"\xef\xbb\xbf<?xml version='1.0'?><!-- hi --><OPML version='1.0'/>"));
    }

    #[test]
    fn big_and_deep_lists_are_bounded() {
        let many: String =
            (0..5000).map(|i| format!("<outline xmlUrl=\"https://f{i}.example/rss\"/>")).collect();
        let subs = parse(format!("<opml><body>{many}</body></opml>").as_bytes()).unwrap();
        assert_eq!(subs.len(), MAX_SUBSCRIPTIONS);
        let deep = format!(
            "<opml><body>{}<outline xmlUrl=\"https://deep.example/rss\"/></body></opml>",
            "<outline>".repeat(10_000)
        );
        assert!(parse(deep.as_bytes()).is_err());
        // A list broken part way keeps what came before.
        let broken = "<opml><body><outline xmlUrl=\"https://a.example/rss\"/><outline xmlUrl=\"https://b";
        assert_eq!(parse(broken.as_bytes()).unwrap().len(), 1);
    }

    #[test]
    fn writes_a_list_that_reads_back() {
        let subs = vec![
            Subscription { url: "https://a.example/rss?x=1&y=2".into(), title: "A <&> \"B\"".into() },
            Subscription { url: "https://c.example/feed".into(), title: String::new() },
        ];
        let xml = write("Feeds", &subs);
        assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<opml version=\"2.0\">"));
        let back = parse(xml.as_bytes()).unwrap();
        assert_eq!(back[0], subs[0]);
        assert_eq!(back[1].url, subs[1].url);
        assert_eq!(back[1].title, "https://c.example/feed");
    }
}
