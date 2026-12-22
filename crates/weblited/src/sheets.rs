//! A page's linked style sheets: finding its `<link rel="stylesheet">`s, and
//! putting each sheet's CSS where its link was, so the page's own rules apply
//! in the order it gave them. From simplehtml's browser example.
//!
//! It runs in the worker, never in weblited itself.

use std::ops::Range;

/// A stylesheet `<link>` in a page: where the tag is, and its `href`.
pub struct SheetLink {
    pub at: Range<usize>,
    pub href: String,
}

/// `html` with each of `links` replaced by a `<style>` holding its sheet from
/// `sheets` (by position), or by nothing where there's none.
pub fn inline(html: &str, links: &[SheetLink], sheets: &[Option<String>]) -> String {
    let mut out = String::with_capacity(html.len() + sheets.iter().flatten().map(String::len).sum::<usize>());
    let mut from = 0;
    for (i, link) in links.iter().enumerate() {
        out.push_str(&html[from..link.at.start]);
        if let Some(Some(css)) = sheets.get(i) {
            // `<\/` is `</` to CSS, but can't end the element early.
            out.push_str("<style>");
            out.push_str(&css.replace("</", "<\\/"));
            out.push_str("</style>");
        }
        from = link.at.end;
    }
    out.push_str(&html[from..]);
    out
}

/// The page's `<link rel="stylesheet">`s for the screen (no `media`, or one
/// that names `all` or `screen`), not alternate ones, in order, skipping
/// comments and the insides of `<script>`s and `<style>`s.
pub fn links(html: &str) -> Vec<SheetLink> {
    let lower = html.to_ascii_lowercase();
    let mut links = Vec::new();
    let mut i = 0;
    while let Some(lt) = lower[i..].find('<').map(|o| i + o) {
        let rest = &lower[lt..];
        let skip_to = |end: &str| rest.find(end).map_or(lower.len(), |o| lt + o + end.len());
        if rest.starts_with("<!--") {
            i = skip_to("-->");
            continue;
        }
        if rest.starts_with("<script") {
            i = skip_to("</script");
            continue;
        }
        if rest.starts_with("<style") {
            i = skip_to("</style");
            continue;
        }
        // A `<` that starts no tag is text.
        if !rest[1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/' || c == '!') {
            i = lt + 1;
            continue;
        }
        let Some(end) = tag_end(&lower, lt) else { break };
        if rest.starts_with("<link") && rest[5..].starts_with(|c: char| c.is_ascii_whitespace() || c == '/') {
            let attrs = attributes(&html[lt + 5..end - 1]);
            let get = |name: &str| attrs.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str());
            let rel = get("rel").unwrap_or("").to_ascii_lowercase();
            let rels: Vec<&str> = rel.split_ascii_whitespace().collect();
            let media = get("media").unwrap_or("").to_ascii_lowercase();
            let for_screen = media.trim().is_empty()
                || media.split(',').any(|m| matches!(m.split_whitespace().next(), Some("all" | "screen")));
            if rels.contains(&"stylesheet")
                && !rels.contains(&"alternate")
                && for_screen
                && let Some(href) = get("href").filter(|h| !h.trim().is_empty())
            {
                links.push(SheetLink { at: lt..end, href: href.trim().to_string() });
            }
        }
        i = end;
    }
    links
}

/// Where the tag starting at `lt` ends (just past its `>`), with quoted
/// attribute values skipped over.
fn tag_end(html: &str, lt: usize) -> Option<usize> {
    let mut quote = None;
    for (o, c) in html[lt..].char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, '>') => return Some(lt + o + 1),
            _ => {}
        }
    }
    None
}

/// A tag's attributes, from what follows its name: each name in lower case,
/// its value with any quotes taken off (and `&amp;` made `&`).
fn attributes(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = text;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
        if rest.is_empty() {
            return out;
        }
        // A stray `=` is part of a name, as a browser has it: always at least one character.
        let first = rest.chars().next().map_or(1, char::len_utf8);
        let end = rest[first..]
            .find(|c: char| c.is_ascii_whitespace() || c == '=' || c == '/')
            .map_or(rest.len(), |o| first + o);
        let name = rest[..end].to_ascii_lowercase();
        rest = rest[end..].trim_start();
        let mut value = "";
        if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start();
            match after.chars().next() {
                Some(q @ ('"' | '\'')) => {
                    let inner = &after[1..];
                    let close = inner.find(q).unwrap_or(inner.len());
                    value = &inner[..close];
                    rest = inner.get(close + 1..).unwrap_or("");
                }
                _ => {
                    let close = after.find(|c: char| c.is_ascii_whitespace()).unwrap_or(after.len());
                    value = &after[..close];
                    rest = &after[close..];
                }
            }
        }
        out.push((name, value.replace("&amp;", "&")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_found_as_a_browser_would() {
        let html = r#"<LINK REL="Stylesheet" HREF='a.css?x=1&amp;y=2'>
<link rel="alternate stylesheet" href="alt.css"><link rel=icon href=i.png>
<link href=b.css rel=stylesheet media="screen and (min-width: 1px)"> 1 < 2 it's
<link rel=stylesheet media="print" href=p.css><link rel=stylesheet href="">
<script>"<link rel=stylesheet href=s.css>"</script><style>/* <link rel=stylesheet href=t.css> */</style>
<!-- <link rel=stylesheet href=u.css> --><link title="a > b" rel=stylesheet href=c.css />"#;
        let found = links(html);
        let hrefs: Vec<&str> = found.iter().map(|l| l.href.as_str()).collect();
        assert_eq!(hrefs, ["a.css?x=1&y=2", "b.css", "c.css"]);
        assert_eq!(&html[found[0].at.clone()], r#"<LINK REL="Stylesheet" HREF='a.css?x=1&amp;y=2'>"#);
    }

    #[test]
    fn broken_tags_end() {
        for html in
            ["<link", "<link =", "<link rel='", "<link rel=stylesheet href=\"x", "<", "<link é=ü>", "<!--"]
        {
            links(html);
        }
    }

    #[test]
    fn sheets_go_where_their_links_were() {
        let html = "<link rel=stylesheet href=a><p>x</p><link rel=stylesheet href=b>";
        let out = inline(html, &links(html), &[Some("p{}</style><b>".into()), None]);
        assert_eq!(out, "<style>p{}<\\/style><b></style><p>x</p>");
    }
}
