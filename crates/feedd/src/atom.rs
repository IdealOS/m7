//! Atom 1.0 (RFC 4287), read into the same [`Channel`] RSS is, leniently and
//! within the same bounds. A text construct's `type` says what it holds:
//! `html` is HTML escaped as text, `xhtml` is markup inline (kept as written,
//! for the HTML normalizer), and `text`, the default, is plain text.
//!
//! It runs in the feed worker, never in feedd itself.

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::rss::{
    Channel, Enclosure, Item, MAX_ENCLOSURES, MAX_HTML, MAX_ITEMS, MAX_SHORT, MAX_URL, cut, entity, push,
};

/// The deepest the elements may nest.
const MAX_DEPTH: usize = 64;

#[derive(Clone, Copy, PartialEq)]
enum Field {
    Title,
    Id,
    AuthorName,
    Published,
    Updated,
    Summary,
    Content,
    Subtitle,
}

impl Field {
    fn max(self) -> usize {
        match self {
            Field::Title | Field::AuthorName | Field::Published | Field::Updated => MAX_SHORT,
            Field::Id => MAX_URL,
            Field::Summary | Field::Content | Field::Subtitle => MAX_HTML,
        }
    }
}

/// How a text construct's content is written.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Text,
    Html,
    Xhtml,
}

/// Where text is going.
struct Target {
    field: Field,
    kind: Kind,
    in_entry: bool,
    depth: usize,
    /// For `xhtml`: where its markup starts in the input.
    start: usize,
}

/// An entry being read, with what it has that RSS has no field for.
#[derive(Default)]
struct Entry {
    item: Item,
    published: String,
    updated: String,
    /// The `rel="alternate"` link, which wins over a link with no `rel`.
    alternate: bool,
}

/// `xml` read as an Atom feed. Errs only if it isn't Atom at all; a feed broken
/// part way keeps what came before the break.
pub fn parse(xml: &[u8]) -> Result<Channel, String> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().check_end_names = false;
    let mut buf = Vec::new();
    let mut stack: Vec<Vec<u8>> = Vec::new();
    let mut channel = Channel::default();
    let mut channel_alternate = false;
    let mut entry: Option<(Entry, usize)> = None;
    let mut target: Option<Target> = None;
    let mut text = String::new();
    let mut seen_root = false;

    loop {
        let before = reader.buffer_position() as usize;
        let event = match reader.read_event_into(&mut buf) {
            Ok(e) => e,
            Err(e) if seen_root => {
                log::debug!("feed: stopped at {}: {e}", reader.buffer_position());
                break;
            }
            Err(e) => return Err(format!("not XML: {e}")),
        };
        match event {
            Event::Start(e) => {
                let name = e.local_name().as_ref().to_vec();
                if !seen_root {
                    seen_root = true;
                    if name != b"feed" {
                        return Err("not an Atom feed".into());
                    }
                }
                if stack.len() >= MAX_DEPTH {
                    break;
                }
                stack.push(name);
                let depth = stack.len();
                let name = stack.last().expect("pushed").as_slice();
                if target.is_some() {
                    // Markup inside a field (xhtml): kept as written.
                } else if name == b"entry" && entry.is_none() && depth == 2 {
                    if channel.items.len() >= MAX_ITEMS {
                        break;
                    }
                    entry = Some((Entry::default(), depth));
                } else if name == b"link" {
                    link(&e, &reader, depth, &mut entry, &mut channel, &mut channel_alternate);
                } else {
                    let parent = stack.get(depth.wrapping_sub(2)).map(Vec::as_slice);
                    let in_entry = entry.as_ref().is_some_and(|(_, at)| depth == at + 1);
                    let in_author =
                        entry.as_ref().is_some_and(|(_, at)| depth == at + 2) && parent == Some(b"author");
                    let at_top = entry.is_none() && depth == 2;
                    let field = match name {
                        b"title" if in_entry || at_top => Some(Field::Title),
                        b"subtitle" if at_top => Some(Field::Subtitle),
                        b"id" if in_entry => Some(Field::Id),
                        b"published" if in_entry => Some(Field::Published),
                        b"updated" if in_entry => Some(Field::Updated),
                        b"summary" if in_entry => Some(Field::Summary),
                        b"content" if in_entry => Some(Field::Content),
                        b"name" if in_author => Some(Field::AuthorName),
                        _ => None,
                    };
                    if let Some(field) = field {
                        let kind = match attr(&e, &reader, b"type").to_ascii_lowercase().as_str() {
                            "html" | "text/html" => Kind::Html,
                            "xhtml" | "application/xhtml+xml" => Kind::Xhtml,
                            _ => Kind::Text,
                        };
                        let start = reader.buffer_position() as usize;
                        target = Some(Target { field, kind, in_entry: entry.is_some(), depth, start });
                        text.clear();
                    }
                }
            }
            Event::Empty(e) => {
                if !seen_root {
                    return Err("not an Atom feed".into());
                }
                if target.is_none() && e.local_name().as_ref() == b"link" {
                    let depth = stack.len() + 1;
                    link(&e, &reader, depth, &mut entry, &mut channel, &mut channel_alternate);
                }
            }
            Event::End(_) => {
                let depth = stack.len();
                if let Some(t) = target.as_ref().filter(|t| t.depth == depth) {
                    let value = if t.kind == Kind::Xhtml {
                        // The markup as written, between the tags.
                        let raw = xml.get(t.start..before).unwrap_or_default();
                        cut(&String::from_utf8_lossy(raw), t.field.max())
                    } else {
                        std::mem::take(&mut text)
                    };
                    let value = value.trim();
                    // Plain text becomes HTML, so `<` in it stays text.
                    let as_html = |v: &str| if t.kind == Kind::Text { escape(v) } else { v.to_string() };
                    if t.in_entry {
                        if let Some((en, _)) = entry.as_mut() {
                            let it = &mut en.item;
                            match t.field {
                                Field::Title => set(&mut it.title, value, MAX_SHORT),
                                Field::Id => set(&mut it.guid, value, MAX_URL),
                                Field::AuthorName => set(&mut it.author, value, MAX_SHORT),
                                Field::Published => set(&mut en.published, value, MAX_SHORT),
                                Field::Updated => set(&mut en.updated, value, MAX_SHORT),
                                Field::Summary => set(&mut it.description, &as_html(value), MAX_HTML),
                                Field::Content => set(&mut it.content, &as_html(value), MAX_HTML),
                                Field::Subtitle => {}
                            }
                        }
                    } else {
                        match t.field {
                            Field::Title => channel.title = cut(value, MAX_SHORT),
                            Field::Subtitle => channel.description = cut(value, MAX_SHORT * 10),
                            _ => {}
                        }
                    }
                    target = None;
                }
                if entry.as_ref().is_some_and(|(_, at)| *at == depth) {
                    let (mut en, _) = entry.take().expect("checked");
                    en.item.date = if en.published.is_empty() { en.updated } else { en.published };
                    channel.items.push(en.item);
                }
                stack.pop();
                if stack.is_empty() {
                    break;
                }
            }
            Event::Text(t) => {
                if let (Some(tg), Ok(s)) = (&target, t.decode()) {
                    push(&mut text, &s, tg.field.max());
                }
            }
            Event::CData(t) => {
                if let Some(tg) = &target {
                    push(&mut text, &String::from_utf8_lossy(&t.into_inner()), tg.field.max());
                }
            }
            Event::GeneralRef(r) => {
                if let Some(tg) = &target {
                    let resolved = match r.resolve_char_ref() {
                        Ok(Some(c)) => c.to_string(),
                        _ => {
                            let name = String::from_utf8_lossy(&r.into_inner()).into_owned();
                            entity(&name).map_or_else(|| format!("&{name};"), str::to_owned)
                        }
                    };
                    push(&mut text, &resolved, tg.field.max());
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    if !seen_root {
        return Err("not an Atom feed".into());
    }
    Ok(channel)
}

/// A `<link>`: an entry's or the feed's page, or an entry's enclosure.
fn link(
    e: &BytesStart,
    reader: &Reader<&[u8]>,
    depth: usize,
    entry: &mut Option<(Entry, usize)>,
    channel: &mut Channel,
    channel_alternate: &mut bool,
) {
    let href = attr(e, reader, b"href");
    if href.is_empty() {
        return;
    }
    let rel = attr(e, reader, b"rel").to_ascii_lowercase();
    match entry {
        Some((en, at)) if depth == *at + 1 => match rel.as_str() {
            "" | "alternate" => {
                if en.item.link.is_empty() || (rel == "alternate" && !en.alternate) {
                    en.item.link = cut(&href, MAX_URL);
                    en.alternate = rel == "alternate";
                }
            }
            "enclosure" if en.item.enclosures.len() < MAX_ENCLOSURES => {
                en.item
                    .enclosures
                    .push(Enclosure { url: cut(&href, MAX_URL), mime: cut(&attr(e, reader, b"type"), 100) });
            }
            _ => {}
        },
        None if depth == 2
            && matches!(rel.as_str(), "" | "alternate")
            && (channel.link.is_empty() || (rel == "alternate" && !*channel_alternate)) =>
        {
            channel.link = cut(&href, MAX_URL);
            *channel_alternate = rel == "alternate";
        }
        _ => {}
    }
}

fn attr(e: &BytesStart, reader: &Reader<&[u8]>, name: &[u8]) -> String {
    e.try_get_attribute(name)
        .ok()
        .flatten()
        .and_then(|a| a.decoded_and_normalized_value(quick_xml::XmlVersion::default(), reader.decoder()).ok())
        .map(|v| v.trim().to_string())
        .unwrap_or_default()
}

/// The first of each wins.
fn set(slot: &mut String, value: &str, max: usize) {
    if slot.is_empty() {
        *slot = cut(value, max);
    }
}

/// Plain text as HTML: escaped, its blank lines made paragraphs.
pub(crate) fn escape(text: &str) -> String {
    let esc = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let paras: Vec<String> =
        esc.split("\n\n").map(str::trim).filter(|p| !p.is_empty()).map(|p| format!("<p>{p}</p>")).collect();
    paras.join("")
}

#[cfg(test)]
mod tests {
    use super::*;

    const FEED: &[u8] = br#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom" xml:lang="en">
  <title type="text">Daring &amp; Bold</title>
  <subtitle>Notes</subtitle>
  <link rel="self" href="https://bold.example/feed"/>
  <link rel="alternate" type="text/html" href="https://bold.example/"/>
  <id>tag:bold.example,2026:feed</id>
  <updated>2026-12-07T10:00:00Z</updated>
  <entry>
    <title type="html">Line &lt;i&gt;7&lt;/i&gt;</title>
    <link rel="related" href="https://other.example/x"/>
    <link rel="alternate" type="text/html" href="https://bold.example/7"/>
    <link rel="enclosure" type="audio/mpeg" href="https://bold.example/7.mp3" length="1"/>
    <id>tag:bold.example,2026:7</id>
    <published>2026-12-07T10:00:00Z</published>
    <updated>2026-12-08T10:00:00Z</updated>
    <author><name>Ana Ruiz</name><uri>https://ana.example</uri></author>
    <summary>Short &lt; sweet</summary>
    <content type="html"><![CDATA[<p>The <b>full</b> story</p>]]></content>
  </entry>
  <entry>
    <title>Inline</title>
    <link href="/8"/>
    <id>urn:8</id>
    <updated>2026-12-06T10:00:00Z</updated>
    <content type="xhtml"><div xmlns="http://www.w3.org/1999/xhtml"><p>An <em>xhtml</em> body</p></div></content>
  </entry>
</feed>"#;

    #[test]
    fn an_atom_feed_is_read() {
        let c = parse(FEED).unwrap();
        assert_eq!(c.title, "Daring & Bold");
        assert_eq!(c.link, "https://bold.example/");
        assert_eq!(c.description, "Notes");
        assert_eq!(c.items.len(), 2);
        let a = &c.items[0];
        assert_eq!(a.title, "Line <i>7</i>");
        assert_eq!(a.link, "https://bold.example/7");
        assert_eq!(a.guid, "tag:bold.example,2026:7");
        assert_eq!(a.author, "Ana Ruiz");
        assert_eq!(a.date, "2026-12-07T10:00:00Z");
        assert_eq!(a.description, "<p>Short &lt; sweet</p>");
        assert_eq!(a.content, "<p>The <b>full</b> story</p>");
        assert_eq!(
            a.enclosures,
            [Enclosure { url: "https://bold.example/7.mp3".into(), mime: "audio/mpeg".into() }]
        );
        let b = &c.items[1];
        assert_eq!((b.link.as_str(), b.date.as_str()), ("/8", "2026-12-06T10:00:00Z"));
        assert!(b.content.contains("<p>An <em>xhtml</em> body</p>"), "{}", b.content);
    }

    #[test]
    fn a_prefixed_atom_feed_is_read() {
        let xml = br#"<atom:feed xmlns:atom="http://www.w3.org/2005/Atom"><atom:title>P</atom:title>
<atom:entry><atom:title>One</atom:title><atom:id>1</atom:id></atom:entry></atom:feed>"#;
        let c = parse(xml).unwrap();
        assert_eq!(c.title, "P");
        assert_eq!(c.items[0].guid, "1");
    }

    #[test]
    fn things_that_arent_atom_are_refused() {
        assert!(parse(b"<rss><channel/></rss>").is_err());
        assert!(parse(b"").is_err());
        assert!(parse(b"\x00\xff").is_err());
    }

    #[test]
    fn hostile_atom_stays_bounded() {
        let mut many = b"<feed>".to_vec();
        for i in 0..MAX_ITEMS + 10 {
            many.extend_from_slice(format!("<entry><id>{i}</id></entry>").as_bytes());
        }
        assert_eq!(parse(&many).unwrap().items.len(), MAX_ITEMS);
        let deep = format!("<feed>{}", "<x>".repeat(10_000));
        assert!(parse(deep.as_bytes()).is_ok());
        let xml = br#"<!DOCTYPE feed [<!ENTITY a "aaaa">]><feed><entry><title>&a;</title></entry></feed>"#;
        assert_eq!(parse(xml).unwrap().items[0].title, "&a;");
    }
}
