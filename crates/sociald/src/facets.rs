//! Rich text for Bluesky: the links, mentions and tags in a post's plain text,
//! each found by where it starts and ends in the text's UTF-8 bytes, which is
//! how Bluesky's facets count (not characters, not UTF-16).
//!
//! What counts:
//! - **Links**: `https://…` and `http://…`, to the next space, less any
//!   punctuation that ends a sentence (`.`, `,`, `)` and the like). Bare
//!   domains (`example.com`) stay text, so a sentence like "see idealos.dev"
//!   only links if it's written out.
//! - **Mentions**: `@` and a handle with a dot in it (`@alice.bsky.social`),
//!   at the start or after a space or `(`. Each is looked up; one that isn't
//!   found stays plain text.
//! - **Tags**: `#` and a word, at the start or after a space, of at most 64
//!   graphemes and not all digits (`#1` is a number, not a tag).

use serde_json::{Value, json};
use unicode_segmentation::UnicodeSegmentation;

/// The most graphemes a tag may have.
pub const MAX_TAG: usize = 64;

/// One thing found in a post's text, and where: `start..end` in its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// The address, as written.
    Link(String),
    /// The handle, without its `@` and in lower case, still to be looked up.
    Mention(String),
    /// The tag, without its `#`.
    Tag(String),
}

/// How many graphemes `text` is: Bluesky's measure of a post's length.
pub fn graphemes(text: &str) -> usize {
    text.graphemes(true).count()
}

/// Punctuation that ends a sentence rather than an address or a word.
fn trailing(c: char) -> bool {
    matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '\'' | '"' | '…')
}

/// Whether a mention or tag may start right after `before` (the char before it).
fn starts_word(before: Option<char>) -> bool {
    before.is_none_or(|c| c.is_whitespace() || c == '(')
}

/// `text[start..]` up to the next space, less trailing punctuation: its end.
fn word_end(text: &str, start: usize) -> usize {
    let rest = &text[start..];
    let end = rest.find(char::is_whitespace).map_or(text.len(), |i| start + i);
    start + text[start..end].trim_end_matches(trailing).len()
}

/// Whether `h` looks like a handle: labels of letters, digits and hyphens,
/// joined by dots, at least two of them, the last not all digits.
fn handle_like(h: &str) -> bool {
    let labels: Vec<&str> = h.split('.').collect();
    h.len() <= 253
        && labels.len() >= 2
        && labels.iter().all(|l| {
            !l.is_empty() && l.len() <= 63 && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
        && !labels.last().is_some_and(|l| l.chars().all(|c| c.is_ascii_digit()))
}

/// The links, mentions and tags in `text`, in order.
pub fn find(text: &str) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        let before = text[..at].chars().next_back();
        let lower = rest.get(..8).unwrap_or(rest).to_ascii_lowercase();
        if (lower.starts_with("https://") || lower.starts_with("http://"))
            && before.is_none_or(|c| !c.is_alphanumeric())
        {
            let end = word_end(text, at);
            let scheme = if lower.starts_with("https://") { 8 } else { 7 };
            if end > at + scheme {
                spans.push(Span { start: at, end, kind: Kind::Link(text[at..end].to_string()) });
                at = end;
                continue;
            }
        }
        if rest.starts_with('@') && starts_word(before) {
            let body = at + 1;
            let end = body
                + text[body..]
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '-'))
                    .unwrap_or(text.len() - body);
            let end = body + text[body..end].trim_end_matches(['.', '-']).len();
            let handle = &text[body..end];
            if handle_like(handle) {
                spans.push(Span { start: at, end, kind: Kind::Mention(handle.to_ascii_lowercase()) });
                at = end;
                continue;
            }
        }
        if rest.starts_with(['#', '＃']) && starts_word(before) {
            let body = at + rest.chars().next().map_or(1, char::len_utf8);
            let end = text[body..]
                .find(|c: char| c.is_whitespace() || (c.is_ascii_punctuation() && c != '_' && c != '-'))
                .map_or(text.len(), |i| body + i);
            let end = body + text[body..end].trim_end_matches(trailing).len();
            let tag = &text[body..end];
            if !tag.is_empty() && !tag.chars().all(|c| c.is_ascii_digit()) && graphemes(tag) <= MAX_TAG {
                spans.push(Span { start: at, end, kind: Kind::Tag(tag.to_string()) });
                at = end;
                continue;
            }
        }
        at += rest.chars().next().map_or(1, char::len_utf8);
    }
    spans
}

/// The facets for `spans`, as `app.bsky.richtext.facet` records: `did_of`
/// turns a mention's handle into its DID, and a mention it can't is left out.
pub fn facets(spans: &[Span], mut did_of: impl FnMut(&str) -> Option<String>) -> Vec<Value> {
    spans
        .iter()
        .filter_map(|s| {
            let feature = match &s.kind {
                Kind::Link(uri) => json!({"$type": "app.bsky.richtext.facet#link", "uri": uri}),
                Kind::Mention(handle) => {
                    json!({"$type": "app.bsky.richtext.facet#mention", "did": did_of(handle)?})
                }
                Kind::Tag(tag) => json!({"$type": "app.bsky.richtext.facet#tag", "tag": tag}),
            };
            Some(json!({"index": {"byteStart": s.start, "byteEnd": s.end}, "features": [feature]}))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What each span covers, as text.
    fn covered(text: &str) -> Vec<(&str, Kind)> {
        find(text).into_iter().map(|s| (&text[s.start..s.end], s.kind)).collect()
    }

    #[test]
    fn links_stop_at_spaces_and_sentence_punctuation() {
        let text = "See https://josh.earth/blog/post?x=1. And (http://a.example/b), done";
        assert_eq!(
            covered(text),
            vec![
                ("https://josh.earth/blog/post?x=1", Kind::Link("https://josh.earth/blog/post?x=1".into())),
                ("http://a.example/b", Kind::Link("http://a.example/b".into())),
            ]
        );
        assert_eq!(covered("https:// alone, and nohttps://x.example"), vec![]);
        assert_eq!(covered("example.com stays text"), vec![]);
    }

    #[test]
    fn offsets_are_utf8_bytes_after_emoji_and_accents() {
        // 👋🏽 is 8 bytes and one grapheme; é is 2 bytes.
        let text = "👋🏽 café @Alice.bsky.social #idealos https://x.example";
        let spans = find(text);
        assert_eq!(spans.len(), 3);
        assert_eq!(spans[0].start, "👋🏽 café ".len());
        assert_eq!(spans[0].start, 15);
        assert_eq!(spans[0].kind, Kind::Mention("alice.bsky.social".into()));
        assert_eq!(&text[spans[1].start..spans[1].end], "#idealos");
        assert_eq!(spans[2].end, text.len(), "a link at the very end");
        assert_eq!(graphemes(text), 52, "the waving hand is one");
    }

    #[test]
    fn mentions_need_a_dot_and_a_word_start() {
        assert_eq!(
            covered("hi @bob.example.com."),
            vec![("@bob.example.com", Kind::Mention("bob.example.com".into()))]
        );
        assert_eq!(covered("mail me at josh@example.com"), vec![], "an email address isn't a mention");
        assert_eq!(covered("@bob and @1.2"), vec![], "no dot; all-digit top label");
        assert_eq!(covered("(@a.b)"), vec![("@a.b", Kind::Mention("a.b".into()))]);
    }

    #[test]
    fn tags_are_words_not_numbers() {
        assert_eq!(
            covered("#IdealOS rocks, #rust_lang! #1 issue a#b ＃全角"),
            vec![
                ("#IdealOS", Kind::Tag("IdealOS".into())),
                ("#rust_lang", Kind::Tag("rust_lang".into())),
                ("＃全角", Kind::Tag("全角".into())),
            ]
        );
        assert_eq!(covered(&format!("#{}", "a".repeat(65))), vec![]);
    }

    #[test]
    fn facets_leave_out_mentions_nobody_has() {
        let text = "@known.example and @nobody.example see https://x.example #t";
        let f = facets(&find(text), |h| (h == "known.example").then(|| "did:plc:k".to_string()));
        assert_eq!(f.len(), 3);
        assert_eq!(f[0]["features"][0]["did"], "did:plc:k");
        assert_eq!(f[0]["index"], json!({"byteStart": 0, "byteEnd": 14}));
        assert_eq!(f[1]["features"][0]["$type"], "app.bsky.richtext.facet#link");
        assert_eq!(f[2]["features"][0]["tag"], "t");
    }
}
