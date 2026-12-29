//! A page's linked style sheets: finding its `<link rel="stylesheet">`s, and
//! putting each sheet's CSS where its link was, so the page's own rules apply
//! in the order it gave them. From simplehtml's browser example.
//!
//! It runs in the worker, never in weblited itself.

use std::ops::Range;

use simplehtml::url::Base;

/// A stylesheet `<link>` in a page: where the tag is, and its `href`.
pub struct SheetLink {
    pub at: Range<usize>,
    pub href: String,
}

/// Where a sheet at `href` in what's at `base` is, as a whole address: `href`
/// itself when it's one already, which `join` leaves to its caller.
pub fn whole(base: Option<&Base>, href: &str) -> Option<String> {
    base?.join(href).or_else(|| Base::parse(href).map(|b| b.url()))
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

/// How deep one sheet's `@import`s go into another's: deeper ones are left out.
pub const MAX_IMPORT_DEPTH: usize = 3;

/// An `@import` at the top of a sheet.
struct Import {
    /// The whole statement, to its `;`.
    at: Range<usize>,
    href: String,
    /// `layer` or `layer(name)`: the layer's name, which may be empty.
    layer: Option<String>,
    /// `supports(…)`'s condition.
    supports: Option<String>,
    /// The media it's for, as written; empty for all.
    media: String,
}

/// Where `open`'s bracket closes, with strings and brackets in between skipped.
fn closes(css: &str, open: usize) -> Option<usize> {
    let bytes = css.as_bytes();
    let (mut depth, mut i) = (0usize, open);
    while i < bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            q @ (b'"' | b'\'') => {
                i += 1;
                while i < bytes.len() && bytes[i] != q {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// The sheet's `@import`s: they come before its rules, with only comments,
/// `@charset` and `@layer a, b;` allowed among them.
fn imports(css: &str) -> Vec<Import> {
    let mut found = Vec::new();
    let mut i = 0;
    loop {
        let rest = &css[i..];
        let trimmed = rest.trim_start();
        i += rest.len() - trimmed.len();
        if let Some(comment) = trimmed.strip_prefix("/*") {
            let Some(end) = comment.find("*/") else { break };
            i += end + 4;
            continue;
        }
        let word = trimmed.get(..8).unwrap_or(trimmed).to_ascii_lowercase();
        if !word.starts_with('@') {
            break;
        }
        // To the statement's `;`: a `{` first means it's a block, and the rules have begun.
        let mut end = None;
        let mut j = 0;
        let bytes = trimmed.as_bytes();
        while j < bytes.len() {
            match bytes[j] {
                b';' => {
                    end = Some(j);
                    break;
                }
                b'{' => break,
                b'(' => match closes(trimmed, j) {
                    Some(close) => j = close,
                    None => break,
                },
                q @ (b'"' | b'\'') => {
                    j += 1;
                    while j < bytes.len() && bytes[j] != q {
                        j += if bytes[j] == b'\\' { 2 } else { 1 };
                    }
                }
                _ => {}
            }
            j += 1;
        }
        let Some(end) = end else { break };
        let at = i..i + end + 1;
        i = at.end;
        if !word.starts_with("@import") {
            if word.starts_with("@charset") || word.starts_with("@layer") {
                continue;
            }
            break;
        }
        if let Some(import) = import(trimmed.get(7..end).unwrap_or(""), at) {
            found.push(import);
        }
    }
    found
}

/// One `@import`, from what's between the word and the `;`.
fn import(text: &str, at: Range<usize>) -> Option<Import> {
    let text = text.trim();
    let quoted = |t: &str| -> Option<(String, usize)> {
        let q = t.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let end = t[1..].find(q)?;
        Some((t[1..1 + end].to_string(), end + 2))
    };
    let (href, used) = match quoted(text) {
        Some(found) => found,
        None => {
            if !text.get(..4)?.eq_ignore_ascii_case("url(") {
                return None;
            }
            let close = closes(text, 3)?;
            let inside = text[4..close].trim();
            (quoted(inside).map(|(href, _)| href).unwrap_or_else(|| inside.to_string()), close + 1)
        }
    };
    let mut rest = text[used..].trim();
    let mut layer = None;
    if rest.get(..6).is_some_and(|w| w.eq_ignore_ascii_case("layer(")) {
        let close = closes(rest, 5)?;
        layer = Some(rest[6..close].trim().to_string());
        rest = rest[close + 1..].trim();
    } else if rest.get(..5).is_some_and(|w| w.eq_ignore_ascii_case("layer"))
        && rest[5..].chars().next().is_none_or(char::is_whitespace)
    {
        layer = Some(String::new());
        rest = rest[5..].trim();
    }
    let mut supports = None;
    if rest.get(..9).is_some_and(|w| w.eq_ignore_ascii_case("supports(")) {
        let close = closes(rest, 8)?;
        supports = Some(rest[9..close].trim().to_string());
        rest = rest[close + 1..].trim();
    }
    (!href.is_empty()).then(|| Import { at, href, layer, supports, media: rest.to_string() })
}

/// `css` (the sheet at `url`) with each `@import` replaced by the sheet it
/// names from `have` (whole address, and its CSS if it could be had), in
/// the `@media`, `@supports` and `@layer` its import gave. One that isn't in
/// `have` is left out and its address added to `need`. `room` is how many
/// more bytes imports may add: a sheet can import itself.
pub fn with_imports(
    css: &str,
    url: &str,
    have: &[(String, Option<String>)],
    need: &mut Vec<String>,
    room: &mut usize,
    depth: usize,
) -> String {
    let imports = imports(css);
    if imports.is_empty() {
        return css.to_string();
    }
    let base = Base::parse(url);
    let mut out = String::with_capacity(css.len());
    let mut from = 0;
    for import in &imports {
        out.push_str(&css[from..import.at.start]);
        from = import.at.end;
        let Some(whole) = self::whole(base.as_ref(), &import.href) else { continue };
        match have.iter().find(|(u, _)| *u == whole) {
            Some((_, Some(sheet))) if depth < MAX_IMPORT_DEPTH && sheet.len() <= *room => {
                *room -= sheet.len();
                let sheet = with_imports(sheet, &whole, have, need, room, depth + 1);
                let mut closing = 0;
                for (rule, condition) in [
                    ("@layer", import.layer.clone()),
                    ("@supports", import.supports.as_ref().map(|c| format!("({c})"))),
                    ("@media", (!import.media.is_empty()).then(|| import.media.clone())),
                ] {
                    if let Some(condition) = condition {
                        out.push_str(&format!("{rule} {condition} {{"));
                        closing += 1;
                    }
                }
                out.push_str(&sheet);
                out.push_str(&"}".repeat(closing));
            }
            Some(_) => {}
            None if depth < MAX_IMPORT_DEPTH && !need.contains(&whole) => need.push(whole),
            None => {}
        }
    }
    out.push_str(&css[from..]);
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
    fn imports_are_read_from_the_top_of_a_sheet() {
        let css = r#"@charset "utf-8"; /* a; b */ @layer base, more;
            @import "a.css";@IMPORT url(b.css) screen and (min-width: 10px);
            @import url("c;).css") layer(base) supports(display: grid) print;
            @import 'd.css' layer;
            @import url();
            p { color: red } @import "late.css";"#;
        let found: Vec<_> =
            imports(css).into_iter().map(|i| (i.href, i.layer, i.supports, i.media)).collect();
        let some = |s: &str| Some(s.to_string());
        assert_eq!(
            found,
            [
                ("a.css".into(), None, None, String::new()),
                ("b.css".into(), None, None, "screen and (min-width: 10px)".into()),
                ("c;).css".into(), some("base"), some("display: grid"), "print".into()),
                ("d.css".into(), some(""), None, String::new()),
            ]
        );
        for broken in [
            "@import",
            "@import \"a",
            "@import url(a",
            "@import \"a\" (",
            "/* @import 'a';",
            "@",
            "@import é;",
        ] {
            assert!(imports(broken).is_empty(), "{broken}");
        }
    }

    #[test]
    fn imports_go_where_they_were_asked_for() {
        let have = [
            ("https://a.example/css/b.css".to_string(), Some("@import '../c.css' layer(x); b{}".to_string())),
            ("https://a.example/c.css".to_string(), Some("c{}".to_string())),
            ("https://a.example/css/gone.css".to_string(), None),
            ("https://a.example/css/loop.css".to_string(), Some("@import 'loop.css'; l{}".to_string())),
        ];
        let expand = |css: &str, room: usize| {
            let (mut need, mut room) = (Vec::new(), room);
            (with_imports(css, "https://a.example/css/a.css", &have, &mut need, &mut room, 0), need)
        };
        let (css, need) =
            expand("@import 'b.css' (max-width: 5px); @import 'gone.css'; @import 'new.css'; a{}", 1000);
        assert_eq!(css, "@media (max-width: 5px) {@layer x {c{}} b{}}   a{}");
        assert_eq!(need, ["https://a.example/css/new.css"]);
        // A sheet that imports itself stops, and nothing's asked for.
        let (css, need) = expand("@import 'loop.css';", 1000);
        assert_eq!((css.matches("l{}").count(), need.len()), (MAX_IMPORT_DEPTH, 0));
        assert_eq!(expand("@import 'c.css'; a{}", 2).0, " a{}");
    }

    #[test]
    fn sheets_go_where_their_links_were() {
        let html = "<link rel=stylesheet href=a><p>x</p><link rel=stylesheet href=b>";
        let out = inline(html, &links(html), &[Some("p{}</style><b>".into()), None]);
        assert_eq!(out, "<style>p{}<\\/style><b></style><p>x</p>");
    }
}
