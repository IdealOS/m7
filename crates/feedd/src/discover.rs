//! Finding a site's feeds from its web page, so a user can paste the site's
//! address: the page's `<link rel="alternate">` elements of a feed type.
//!
//! This reads only `<link>` tags, leniently, from the start of the page (the
//! `<head>`, where they belong), and runs in the feed worker, never in feedd.

/// How much of a page is looked through.
const MAX_LOOK: usize = 512 * 1024;
/// The most feeds a page may name.
pub const MAX_FOUND: usize = 4;

/// Whether `bytes` looks like an HTML page rather than a feed.
pub fn looks_like_html(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(1024)];
    let head = String::from_utf8_lossy(head).to_ascii_lowercase();
    head.contains("<!doctype html") || head.contains("<html") || head.contains("<head")
}

/// The feed addresses `html` names, as written (relative ones are resolved by
/// the caller), RSS and Atom first, then JSON Feed.
pub fn feeds(html: &[u8]) -> Vec<String> {
    let html = String::from_utf8_lossy(&html[..html.len().min(MAX_LOOK)]);
    let lower = html.to_ascii_lowercase();
    let mut found: Vec<(u8, String)> = Vec::new();
    let mut at = 0;
    while let Some(i) = lower[at..].find("<link") {
        let start = at + i + 5;
        let Some(end) = lower[start..].find('>').map(|e| start + e) else { break };
        at = end;
        let attrs = attributes(&html[start..end]);
        let get = |n: &str| attrs.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str()).unwrap_or("");
        if !get("rel").split_ascii_whitespace().any(|r| r.eq_ignore_ascii_case("alternate")) {
            continue;
        }
        let rank = match get("type").trim().to_ascii_lowercase().as_str() {
            "application/rss+xml" | "application/atom+xml" | "application/rdf+xml" => 0,
            "application/feed+json" | "application/json" => 1,
            _ => continue,
        };
        let href = get("href").trim();
        if href.is_empty() || href.len() > 4096 || found.iter().any(|(_, h)| h == href) {
            continue;
        }
        found.push((rank, href.to_string()));
        if found.len() >= MAX_FOUND * 2 {
            break;
        }
    }
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().map(|(_, h)| h).take(MAX_FOUND).collect()
}

/// A tag's attributes, names lower-cased, values unquoted and with the common
/// entities decoded.
fn attributes(s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') {
            i += 1;
        }
        let name_start = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'=' && b[i] != b'/' {
            i += 1;
        }
        let name = s[name_start..i].to_ascii_lowercase();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < b.len() && b[i] == b'=' {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                let q = b[i];
                let start = i + 1;
                let end = b[start..].iter().position(|&c| c == q).map_or(b.len(), |e| start + e);
                value = s[start..end].to_string();
                i = end + 1;
            } else {
                let start = i;
                while i < b.len() && !b[i].is_ascii_whitespace() {
                    i += 1;
                }
                value = s[start..i].to_string();
            }
        }
        if !name.is_empty() {
            out.push((name, value.replace("&amp;", "&").replace("&quot;", "\"").replace("&#39;", "'")));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pages_feeds_are_found() {
        let page = br#"<!DOCTYPE html><html><head>
<link rel="stylesheet" href="/s.css">
<LINK REL="alternate" TYPE="application/feed+json" HREF="/feed.json">
<link rel=alternate type=application/atom+xml title="Atom" href="/atom.xml" />
<link rel="alternate" type="application/rss+xml" href="https://x.example/rss?a=1&amp;b=2">
<link rel="alternate" hreflang="fr" href="/fr/">
<link rel="alternate" type="application/rss+xml" href="/atom.xml">
</head><body>"#;
        assert!(looks_like_html(page));
        assert_eq!(feeds(page), ["/atom.xml", "https://x.example/rss?a=1&b=2", "/feed.json"]);
    }

    #[test]
    fn feeds_arent_pages() {
        assert!(!looks_like_html(b"<?xml version='1.0'?><rss><channel/></rss>"));
        assert!(!looks_like_html(b"{\"version\": \"https://jsonfeed.org/version/1.1\"}"));
        assert!(feeds(b"<html><head></head><body><link").is_empty());
    }
}
