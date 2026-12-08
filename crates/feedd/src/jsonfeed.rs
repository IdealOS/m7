//! JSON Feed 1.0 and 1.1 (<https://www.jsonfeed.org/version/1.1/>), read into
//! the same [`Channel`] RSS is, within the same bounds.
//!
//! It runs in the feed worker, never in feedd itself.

use serde_json::Value;

use crate::atom::escape;
use crate::rss::{Channel, Enclosure, Item, MAX_ENCLOSURES, MAX_HTML, MAX_ITEMS, MAX_SHORT, MAX_URL, cut};

/// `bytes` read as a JSON Feed. Errs if it isn't JSON, or isn't a JSON Feed.
pub fn parse(bytes: &[u8]) -> Result<Channel, String> {
    let v: Value = serde_json::from_slice(bytes).map_err(|e| format!("not JSON: {e}"))?;
    let version = v.get("version").and_then(Value::as_str).unwrap_or("");
    if !version.starts_with("https://jsonfeed.org/version/") {
        return Err("not a JSON Feed".into());
    }
    let s = |o: &Value, k: &str, max: usize| cut(o.get(k).and_then(Value::as_str).unwrap_or("").trim(), max);
    let mut channel = Channel {
        title: s(&v, "title", MAX_SHORT),
        link: s(&v, "home_page_url", MAX_URL),
        description: s(&v, "description", MAX_SHORT * 10),
        items: Vec::new(),
    };
    let feed_author = author(&v);
    for it in v.get("items").and_then(Value::as_array).into_iter().flatten().take(MAX_ITEMS) {
        if !it.is_object() {
            continue;
        }
        let id = match it.get("id") {
            Some(Value::String(s)) => s.trim().to_string(),
            Some(Value::Number(n)) => n.to_string(),
            _ => String::new(),
        };
        let mut link = s(it, "url", MAX_URL);
        if link.is_empty() {
            link = s(it, "external_url", MAX_URL);
        }
        let html = s(it, "content_html", MAX_HTML);
        let content = if html.is_empty() { escape(&s(it, "content_text", MAX_HTML)) } else { html };
        let summary = s(it, "summary", MAX_SHORT * 10);
        let mut date = s(it, "date_published", MAX_SHORT);
        if date.is_empty() {
            date = s(it, "date_modified", MAX_SHORT);
        }
        let enclosures = it
            .get("attachments")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|a| {
                let url = s(a, "url", MAX_URL);
                (!url.is_empty()).then(|| Enclosure { url, mime: s(a, "mime_type", 100) })
            })
            .take(MAX_ENCLOSURES)
            .collect();
        let a = author(it);
        channel.items.push(Item {
            title: s(it, "title", MAX_SHORT),
            link,
            guid: cut(&id, MAX_URL),
            author: if a.is_empty() { feed_author.clone() } else { a },
            date,
            description: escape(&summary),
            content,
            enclosures,
        });
    }
    Ok(channel)
}

/// The first author's name: 1.1's `authors`, or 1.0's `author`.
fn author(o: &Value) -> String {
    let first =
        o.get("authors").and_then(Value::as_array).and_then(|a| a.first()).or_else(|| o.get("author"));
    cut(first.and_then(|a| a.get("name")).and_then(Value::as_str).unwrap_or("").trim(), MAX_SHORT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_json_feed_is_read() {
        let json = br#"{
          "version": "https://jsonfeed.org/version/1.1",
          "title": "Micro", "home_page_url": "https://micro.example/",
          "authors": [{"name": "Kim"}],
          "items": [
            {"id": "1", "url": "https://micro.example/1", "title": "One",
             "content_html": "<p>Hi <b>there</b></p>", "date_published": "2026-12-07T10:00:00Z",
             "attachments": [{"url": "https://micro.example/1.mp3", "mime_type": "audio/mpeg"}]},
            {"id": 2, "content_text": "Plain <text>\n\nTwo paras", "authors": [{"name": "Lee"}]},
            "nonsense"
          ]}"#;
        let c = parse(json).unwrap();
        assert_eq!((c.title.as_str(), c.link.as_str()), ("Micro", "https://micro.example/"));
        assert_eq!(c.items.len(), 2);
        let a = &c.items[0];
        assert_eq!((a.guid.as_str(), a.author.as_str()), ("1", "Kim"));
        assert_eq!(a.content, "<p>Hi <b>there</b></p>");
        assert_eq!(a.date, "2026-12-07T10:00:00Z");
        assert_eq!(a.enclosures[0].mime, "audio/mpeg");
        let b = &c.items[1];
        assert_eq!((b.guid.as_str(), b.author.as_str()), ("2", "Lee"));
        assert_eq!(b.content, "<p>Plain &lt;text&gt;</p><p>Two paras</p>");
    }

    #[test]
    fn other_json_is_refused() {
        assert!(parse(br#"{"title": "x"}"#).is_err());
        assert!(parse(b"[1,2]").is_err());
        assert!(parse(b"{").is_err());
    }
}
