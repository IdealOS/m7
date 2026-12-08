//! RSS as it's found: 2.0, and 0.9x and 1.0 (RDF), whose items sit outside
//! the channel. This reads only what the Feeds app shows, and reads it
//! leniently, since feeds are often not quite XML (HTML entities such as
//! `&nbsp;`, a stray `&`). What it can't read past, it stops at, keeping the
//! items before.
//!
//! It runs in the feed worker, never in feedd itself.

use quick_xml::Reader;
use quick_xml::events::Event;

/// The most items read from one feed. Feeds put their newest first.
pub const MAX_ITEMS: usize = 200;
/// The most text kept of a title, author or the like.
pub const MAX_SHORT: usize = 1000;
/// The most of a link or guid.
pub const MAX_URL: usize = 4096;
/// The most HTML kept of one item.
pub const MAX_HTML: usize = 1024 * 1024;
/// The deepest the elements may nest.
const MAX_DEPTH: usize = 64;

/// A channel as read.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Channel {
    pub title: String,
    pub link: String,
    pub description: String,
    pub items: Vec<Item>,
}

/// An item as read: text, its HTML not yet looked at.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Item {
    pub title: String,
    pub link: String,
    pub guid: String,
    pub author: String,
    /// The date as written.
    pub date: String,
    /// `description`, which is HTML in practice.
    pub description: String,
    /// `content:encoded`, the full HTML, if the feed has it.
    pub content: String,
    /// Media files it carries (a podcast's episode): `<enclosure>`.
    pub enclosures: Vec<Enclosure>,
}

/// A file an item carries, by its address and MIME type.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Enclosure {
    pub url: String,
    pub mime: String,
}

/// The most enclosures kept of one item.
pub const MAX_ENCLOSURES: usize = 4;

#[derive(Clone, Copy, PartialEq)]
enum Field {
    Title,
    Link,
    Guid,
    Author,
    Date,
    Description,
    Content,
}

impl Field {
    fn of(name: &[u8]) -> Option<Field> {
        Some(match name {
            b"title" => Field::Title,
            b"link" => Field::Link,
            b"guid" => Field::Guid,
            b"author" | b"dc:creator" => Field::Author,
            b"pubDate" | b"dc:date" => Field::Date,
            b"description" => Field::Description,
            b"content:encoded" => Field::Content,
            _ => return None,
        })
    }

    fn max(self) -> usize {
        match self {
            Field::Title | Field::Author | Field::Date => MAX_SHORT,
            Field::Link | Field::Guid => MAX_URL,
            Field::Description | Field::Content => MAX_HTML,
        }
    }
}

/// Where text is going: a field of the channel or of the current item.
struct Target {
    field: Field,
    in_item: bool,
    /// The stack depth of the field's element.
    depth: usize,
}

/// `xml` read as RSS. Errs only if it isn't RSS at all; a feed broken part
/// way keeps what came before the break.
pub fn parse(xml: &[u8]) -> Result<Channel, String> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().check_end_names = false;
    let mut buf = Vec::new();
    let mut stack: Vec<Vec<u8>> = Vec::new();
    let mut channel = Channel::default();
    let mut item: Option<(Item, usize)> = None;
    let mut target: Option<Target> = None;
    let mut text = String::new();
    let mut seen_root = false;
    let mut is_rss = false;

    loop {
        let event = match reader.read_event_into(&mut buf) {
            Ok(e) => e,
            Err(e) if is_rss => {
                log::debug!("feed: stopped at {}: {e}", reader.buffer_position());
                break;
            }
            Err(e) => return Err(format!("not XML: {e}")),
        };
        match event {
            Event::Start(e) => {
                let name = e.name().as_ref().to_vec();
                if !seen_root {
                    seen_root = true;
                    is_rss = matches!(name.as_slice(), b"rss" | b"rdf:RDF" | b"RDF");
                    if !is_rss {
                        return Err("not an RSS feed".into());
                    }
                }
                if stack.len() >= MAX_DEPTH {
                    break;
                }
                stack.push(name);
                let depth = stack.len();
                let name = stack.last().expect("pushed").as_slice();
                if target.is_some() {
                    // Markup inside a field (XHTML in a description): its text
                    // goes to the field.
                } else if name == b"item" && item.is_none() {
                    if channel.items.len() >= MAX_ITEMS {
                        break;
                    }
                    item = Some((Item::default(), depth));
                } else if let Some(field) = Field::of(name) {
                    let parent = stack.get(depth.wrapping_sub(2)).map(Vec::as_slice);
                    if let Some((_, at)) = &item {
                        if depth == at + 1 {
                            target = Some(Target { field, in_item: true, depth });
                        }
                    } else if parent == Some(b"channel")
                        && matches!(field, Field::Title | Field::Link | Field::Description)
                    {
                        target = Some(Target { field, in_item: false, depth });
                    }
                    text.clear();
                }
            }
            Event::Empty(e) => {
                if !seen_root {
                    return Err("not an RSS feed".into());
                }
                // `<link/>` and the like carry nothing; an item's
                // `<enclosure/>` names a media file.
                if e.name().as_ref() == b"enclosure"
                    && let Some((it, at)) = item.as_mut()
                    && stack.len() == *at
                    && it.enclosures.len() < MAX_ENCLOSURES
                {
                    let attr = |n: &[u8]| {
                        e.try_get_attribute(n)
                            .ok()
                            .flatten()
                            .and_then(|a| {
                                a.decoded_and_normalized_value(
                                    quick_xml::XmlVersion::default(),
                                    reader.decoder(),
                                )
                                .ok()
                            })
                            .map(|v| v.trim().to_string())
                            .unwrap_or_default()
                    };
                    let url = attr(b"url");
                    if !url.is_empty() {
                        it.enclosures
                            .push(Enclosure { url: cut(&url, MAX_URL), mime: cut(&attr(b"type"), 100) });
                    }
                }
            }
            Event::End(_) => {
                let depth = stack.len();
                if let Some(t) = target.as_ref().filter(|t| t.depth == depth) {
                    let value = std::mem::take(&mut text);
                    let value = value.trim();
                    if t.in_item {
                        if let Some((it, _)) = item.as_mut() {
                            set(it, t.field, value);
                        }
                    } else {
                        match t.field {
                            Field::Title => channel.title = cut(value, MAX_SHORT),
                            Field::Link => channel.link = cut(value, MAX_URL),
                            _ => channel.description = cut(value, MAX_SHORT * 10),
                        }
                    }
                    target = None;
                }
                if item.as_ref().is_some_and(|(_, at)| *at == depth) {
                    let (it, _) = item.take().expect("checked");
                    channel.items.push(it);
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
            Event::DocType(_) => {
                // A DOCTYPE could define entities; none are expanded here.
            }
            _ => {}
        }
        buf.clear();
    }
    if !is_rss {
        return Err("not an RSS feed".into());
    }
    Ok(channel)
}

fn set(it: &mut Item, field: Field, value: &str) {
    let slot = match field {
        Field::Title => &mut it.title,
        Field::Link => &mut it.link,
        Field::Guid => &mut it.guid,
        Field::Author => &mut it.author,
        Field::Date => &mut it.date,
        Field::Description => &mut it.description,
        Field::Content => &mut it.content,
    };
    // The first of each wins (an item with two links keeps the first).
    if slot.is_empty() {
        *slot = cut(value, field.max());
    }
}

/// `s` added to `text`, as long as `text` stays within `max` bytes.
pub(crate) fn push(text: &mut String, s: &str, max: usize) {
    if text.len() < max {
        text.push_str(&cut(s, max - text.len()));
    }
}

/// At most `max` bytes of `s`, cut at a character.
pub(crate) fn cut(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

/// XML's own entities, and the HTML ones feeds use most without declaring.
/// One not known stays as written.
pub(crate) fn entity(name: &str) -> Option<&'static str> {
    Some(match name {
        "lt" => "<",
        "gt" => ">",
        "amp" => "&",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => "\u{a0}",
        "mdash" => "—",
        "ndash" => "–",
        "hellip" => "…",
        "lsquo" => "‘",
        "rsquo" => "’",
        "ldquo" => "“",
        "rdquo" => "”",
        "laquo" => "«",
        "raquo" => "»",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "bull" => "•",
        "middot" => "·",
        "eacute" => "é",
        "egrave" => "è",
        "aacute" => "á",
        "agrave" => "à",
        "ouml" => "ö",
        "uuml" => "ü",
        "auml" => "ä",
        "szlig" => "ß",
        "ccedil" => "ç",
        "ntilde" => "ñ",
        "euro" => "€",
        "pound" => "£",
        "deg" => "°",
        "times" => "×",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_rss_2_feed_is_read() {
        let xml = br#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:content="http://purl.org/rss/1.0/modules/content/"
     xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:atom="http://www.w3.org/2005/Atom">
<channel>
  <title>Tram Notes</title>
  <link>https://tram.example/</link>
  <atom:link href="https://tram.example/feed.xml" rel="self"/>
  <description>Rides &amp; routes</description>
  <image><title>Logo</title><link>https://tram.example/</link></image>
  <item>
    <title>Line 7 is back</title>
    <link>https://tram.example/line-7</link>
    <guid isPermaLink="false">tag:tram.example,2026:7</guid>
    <dc:creator><![CDATA[Ana Ruiz]]></dc:creator>
    <pubDate>Mon, 07 Dec 2026 10:00:00 GMT</pubDate>
    <description>&lt;p&gt;Short &amp;amp; sweet&lt;/p&gt;</description>
    <content:encoded><![CDATA[<p>The <b>full</b> story&nbsp;</p>]]></content:encoded>
  </item>
  <item><title>Caf&eacute; stop&#8217;s new &nbsp;hours</title><description>x</description></item>
</channel></rss>"#;
        let c = parse(xml).unwrap();
        assert_eq!(c.title, "Tram Notes");
        assert_eq!(c.link, "https://tram.example/");
        assert_eq!(c.description, "Rides & routes");
        assert_eq!(c.items.len(), 2);
        let i = &c.items[0];
        assert_eq!(i.title, "Line 7 is back");
        assert_eq!(i.link, "https://tram.example/line-7");
        assert_eq!(i.guid, "tag:tram.example,2026:7");
        assert_eq!(i.author, "Ana Ruiz");
        assert_eq!(i.date, "Mon, 07 Dec 2026 10:00:00 GMT");
        assert_eq!(i.description, "<p>Short &amp; sweet</p>");
        assert_eq!(i.content, "<p>The <b>full</b> story&nbsp;</p>");
        assert_eq!(c.items[1].title, "Café stop’s new \u{a0}hours");
    }

    #[test]
    fn rss_1_items_outside_the_channel_are_read() {
        let xml = br#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns="http://purl.org/rss/1.0/">
<channel rdf:about="https://x.example/"><title>Old</title><link>https://x.example/</link></channel>
<item rdf:about="https://x.example/1"><title>One</title><link>https://x.example/1</link><dc:date>2026-12-07T10:00:00Z</dc:date></item>
</rdf:RDF>"#;
        let c = parse(xml).unwrap();
        assert_eq!(c.title, "Old");
        assert_eq!(c.items[0].title, "One");
        assert_eq!(c.items[0].date, "2026-12-07T10:00:00Z");
    }

    #[test]
    fn a_feed_broken_part_way_keeps_what_came_before() {
        let xml = b"<rss><channel><title>T</title><item><title>A</title></item><item><title>B</title></item><item><title>C &bogus <</title></item>";
        let c = parse(xml).unwrap();
        let titles: Vec<_> = c.items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles[..2], ["A", "B"]);
    }

    #[test]
    fn things_that_arent_rss_are_refused() {
        assert!(parse(b"<html><body>hi</body></html>").is_err());
        assert!(parse(b"<feed xmlns='http://www.w3.org/2005/Atom'></feed>").is_err());
        assert!(parse(b"").is_err());
        assert!(parse(b"\x00\xff garbage").is_err());
    }

    #[test]
    fn hostile_feeds_stay_bounded() {
        // Entities a DOCTYPE defines are never expanded (no billion laughs).
        let xml = br#"<!DOCTYPE rss [<!ENTITY a "aaaaaaaaaa"><!ENTITY b "&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;">]>
<rss><channel><item><title>&b;&b;&b;</title></item></channel></rss>"#;
        assert_eq!(parse(xml).unwrap().items[0].title, "&b;&b;&b;");
        // Too many items: the first MAX_ITEMS are kept.
        let mut many = b"<rss><channel>".to_vec();
        for i in 0..MAX_ITEMS + 50 {
            many.extend_from_slice(format!("<item><title>{i}</title></item>").as_bytes());
        }
        assert_eq!(parse(&many).unwrap().items.len(), MAX_ITEMS);
        // Deep nesting stops rather than recursing.
        let deep = format!("<rss><channel>{}", "<x>".repeat(10_000));
        assert!(parse(deep.as_bytes()).is_ok());
        // A huge title is cut.
        let big = format!("<rss><channel><item><title>{}</title></item></channel></rss>", "é".repeat(5000));
        let t = &parse(big.as_bytes()).unwrap().items[0].title;
        assert!(t.len() <= MAX_SHORT && t.starts_with('é'));
    }
}
