//! Emoji by name, for typing: `:tad` finds 🎉. The names are GitHub's, which Slack's
//! and Discord's are close to.
//!
//! The Companion's notes offer the same ones, in the same order, from
//! `clients/todo-mac/src/emoji.json`, which a test here keeps in step.

use std::sync::LazyLock;

/// Names that come before others as well matched: what people send most.
const COMMON: &[&str] = &[
    "smile",
    "joy",
    "heart",
    "thumbsup",
    "+1",
    "-1",
    "tada",
    "fire",
    "eyes",
    "pray",
    "clap",
    "wave",
    "rocket",
    "sob",
    "thinking",
    "sunglasses",
    "wink",
    "grin",
    "laughing",
    "sweat_smile",
    "rofl",
    "heart_eyes",
    "blush",
    "cry",
    "angry",
    "scream",
    "shrug",
    "facepalm",
    "ok_hand",
    "muscle",
    "raised_hands",
    "100",
    "sparkles",
    "star",
    "warning",
    "white_check_mark",
    "x",
    "question",
    "exclamation",
    "bulb",
    "memo",
    "calendar",
    "pushpin",
    "bug",
    "coffee",
    "beer",
    "pizza",
    "cake",
    "birthday",
    "gift",
    "sunny",
    "umbrella",
    "snowflake",
    "rainbow",
    "dog",
    "cat",
    "house",
    "car",
    "airplane",
    "books",
    "email",
    "phone",
];

/// Every name with its emoji: the common ones first, then the shorter first.
static NAMES: LazyLock<Vec<(&'static str, &'static str)>> = LazyLock::new(|| {
    let mut names: Vec<_> =
        emojis::iter().flat_map(|e| e.shortcodes().map(move |name| (name, e.as_str()))).collect();
    let place = |name: &str| COMMON.iter().position(|c| *c == name).unwrap_or(COMMON.len());
    names.sort_by_key(|(name, _)| (place(name), name.len()));
    names
});

/// The longest name looked for.
const MAX_NAME: usize = 40;

/// The emoji name being typed just before a caret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Typed {
    /// How many characters it is, its colon with it (and the closing one).
    pub len: usize,
    pub name: String,
    /// Whether a colon ends it: `:tada:`.
    pub closed: bool,
}

/// The emoji name that ends `before`, the text before a caret: a colon that isn't in
/// or after a word (`10:30`, `std::fs`), then a letter (or `+1`) and on.
pub fn typed(before: &str) -> Option<Typed> {
    let (before, closed) = match before.strip_suffix(':') {
        Some(rest) => (rest, true),
        None => (before, false),
    };
    let named = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-');
    let start = before.trim_end_matches(named).len();
    let (name, lead) = (&before[start..], before[..start].strip_suffix(':')?);
    let first = name.chars().next()?;
    let after_word = lead.ends_with(|c: char| c.is_alphanumeric() || matches!(c, ':' | '/'));
    if after_word || !(first.is_ascii_alphabetic() || first == '+') || name.len() > MAX_NAME {
        return None;
    }
    Some(Typed { len: 1 + name.len() + closed as usize, name: name.to_ascii_lowercase(), closed })
}

/// The emoji called exactly `name`.
pub fn called(name: &str) -> Option<&'static str> {
    emojis::get_by_shortcode(name).map(emojis::Emoji::as_str)
}

/// The first `most` emoji whose names match `name`, each with the name that does:
/// those that start with it, then those with a word that does, then any with it.
pub fn matching(name: &str, most: usize) -> Vec<(&'static str, &'static str)> {
    let rank = |n: &str| {
        if n == name {
            Some(0)
        } else if n.starts_with(name) {
            Some(1)
        } else if n.split(['_', '-']).any(|w| w.starts_with(name)) {
            Some(2)
        } else {
            n.contains(name).then_some(3)
        }
    };
    let mut found: Vec<_> = NAMES.iter().filter_map(|&(n, e)| Some((rank(n)?, n, e))).collect();
    found.sort_by_key(|f| f.0);
    let mut out: Vec<(&str, &str)> = Vec::new();
    for (_, n, e) in found {
        if out.len() == most {
            break;
        }
        if out.iter().all(|o| o.1 != e) {
            out.push((n, e));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colon_and_a_letter_start_a_name() {
        let name = |s: &str| typed(s).map(|t| (t.len, t.name, t.closed));
        assert_eq!(name("Yes :t"), Some((2, "t".into(), false)));
        assert_eq!(name(":Tad"), Some((4, "tad".into(), false)));
        assert_eq!(name("(:+1:"), Some((4, "+1".into(), true)));
        assert_eq!(name("🎉:heart_e"), Some((8, "heart_e".into(), false)));
        for not in
            ["", ":", "at 10:30", "10:am", "std::fs", "note:this", ": t", ":3", "http://a:b", "a:b:", "::"]
        {
            assert_eq!(name(not), None, "{not}");
        }
    }

    #[test]
    fn names_that_start_with_whats_typed_come_first() {
        assert_eq!(matching("tad", 8)[0], ("tada", "🎉"));
        assert_eq!(matching("s", 3)[0], ("smile", "😄"));
        let hearts = matching("heart", 8);
        assert_eq!((hearts.len(), hearts[0].0), (8, "heart"));
        let mut once: Vec<_> = hearts.iter().map(|h| h.1).collect();
        once.sort();
        once.dedup();
        assert_eq!(once.len(), 8, "each once");
        assert!(matching("eyes", 8).iter().any(|m| m.0 == "heart_eyes"));
        assert_eq!(matching("qqq", 8), []);
        assert_eq!(called("tada"), Some("🎉"));
    }

    /// Run with `UPDATE_EMOJI=1` to write it.
    #[test]
    fn the_companion_has_the_same_names() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../clients/todo-mac/src/emoji.json");
        let rows: Vec<String> = NAMES.iter().map(|n| serde_json::to_string(n).unwrap()).collect();
        let now = format!("[\n  {}\n]\n", rows.join(",\n  ").replace("\",\"", "\", \""));
        if std::env::var_os("UPDATE_EMOJI").is_some() {
            std::fs::write(path, &now).unwrap();
        }
        assert!(
            std::fs::read_to_string(path).unwrap_or_default() == now,
            "run this test with UPDATE_EMOJI=1"
        );
    }
}
