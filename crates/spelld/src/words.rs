//! Finding the words in a text: which runs of letters to look up, and which to
//! leave alone because they aren't meant as words (addresses, file names,
//! things with digits, initials).

use std::ops::Range;

/// The alphabet a word is written in. A dictionary knows nothing of words in
/// another, so they're left alone rather than all called wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Script {
    Latin,
    Greek,
    Cyrillic,
    Other,
}

impl Script {
    pub fn of(c: char) -> Script {
        match c {
            'A'..='Z' | 'a'..='z' | '\u{AA}'..='\u{24F}' | '\u{1E00}'..='\u{1EFF}' => Script::Latin,
            '\u{370}'..='\u{3FF}' | '\u{1F00}'..='\u{1FFF}' => Script::Greek,
            '\u{400}'..='\u{52F}' => Script::Cyrillic,
            _ => Script::Other,
        }
    }
}

/// A word to look up.
#[derive(Debug, PartialEq, Eq)]
pub struct Word {
    /// Where it is, in bytes.
    pub bytes: Range<usize>,
    /// It as a dictionary has it: a plain apostrophe, no soft hyphens.
    pub text: String,
}

fn apostrophe(c: char) -> bool {
    matches!(c, '\'' | '\u{2019}')
}

/// Soft hyphens and joiners: in a word, but not letters of it.
fn invisible(c: char) -> bool {
    matches!(c, '\u{AD}' | '\u{200B}'..='\u{200D}' | '\u{2060}')
}

/// An accent written after its letter.
fn accent(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36F}')
}

fn in_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || apostrophe(c) || invisible(c) || accent(c)
}

/// Whether a run between spaces is an address, a path or a tag and not prose.
fn not_prose(run: &str) -> bool {
    let start = run.trim_start_matches(['(', '[', '<', '"', '\u{201C}', '\'']);
    if run.contains("://") || run.contains('@') || run.contains('\\') || start.starts_with(['/', '~', '#']) {
        return true;
    }
    // `example.com`, `notes.txt` and `e.g.`: a full stop with a small letter after it.
    let mut before = ' ';
    let mut chars = run.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '.' && before.is_alphanumeric() && chars.peek().is_some_and(|n| n.is_lowercase()) {
            return true;
        }
        before = c;
    }
    false
}

/// The words of `text` written in `script`, in order.
pub fn words(text: &str, script: Script) -> Vec<Word> {
    let mut found = Vec::new();
    for run in runs(text, 0, |c| !c.is_whitespace()) {
        if not_prose(&text[run.clone()]) {
            continue;
        }
        for word in runs(&text[run.clone()], run.start, in_word) {
            found.extend(word_at(text, word, script));
        }
    }
    found
}

/// The runs of `text` whose characters all pass `keep`, as bytes from `offset`.
fn runs(text: &str, offset: usize, keep: impl Fn(char) -> bool) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices() {
        match (keep(c), start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                found.push(offset + s..offset + i);
                start = None;
            }
            _ => {}
        }
    }
    found.extend(start.map(|s| offset + s..offset + text.len()));
    found
}

fn word_at(text: &str, bytes: Range<usize>, script: Script) -> Option<Word> {
    // Quotation marks around it aren't part of it.
    let whole = &text[bytes.clone()];
    let trimmed = whole.trim_start_matches(apostrophe);
    let start = bytes.start + whole.len() - trimmed.len();
    let trimmed = trimmed.trim_end_matches(apostrophe);
    let bytes = start..start + trimmed.len();

    let letters: Vec<char> = trimmed.chars().filter(|c| c.is_alphabetic()).collect();
    let other = |c: char| c.is_numeric() || c == '_';
    if letters.len() < 2 || trimmed.contains(other) || letters.iter().any(|&c| Script::of(c) != script) {
        return None;
    }
    // Initials (`NASA`, `PDFs`, `API's`) and names such as `iPhone` and `JavaScript`.
    let small_then_capital = letters.windows(2).any(|w| w[0].is_lowercase() && w[1].is_uppercase());
    let stem = letters.strip_suffix(&['s']).filter(|s| s.len() > 1).unwrap_or(&letters);
    if small_then_capital || !stem.iter().any(|c| c.is_lowercase()) {
        return None;
    }
    let text =
        trimmed.chars().filter(|&c| !invisible(c)).map(|c| if apostrophe(c) { '\'' } else { c }).collect();
    Some(Word { bytes, text })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Vec<String> {
        words(text, Script::Latin).into_iter().map(|w| w.text).collect()
    }

    #[test]
    fn words_are_what_someone_meant_to_spell() {
        assert_eq!(
            found("Don\u{2019}t \u{2018}quote\u{2019} well-known dogs\u{2019} (tea)."),
            ["Don't", "quote", "well", "known", "dogs", "tea"]
        );
        assert_eq!(
            found("co\u{AD}operate na\u{EF}ve cafe\u{301}"),
            ["cooperate", "na\u{EF}ve", "cafe\u{301}"]
        );
        assert_eq!(found(""), [""; 0]);
    }

    #[test]
    fn what_isnt_prose_is_left_alone() {
        assert_eq!(
            found("see https://moxon.example/a-pge or (www.exmple.com), notes.txt, e.g. me@hme.org"),
            ["see", "or"]
        );
        assert_eq!(found("~/projcts /usr/lbin #tgs C:\\Usrs snake_cse"), [""; 0]);
        assert_eq!(found("NASA PDFs API\u{2019}s iPhone JavaScript 3rd B2B x"), [""; 0]);
        assert_eq!(found("the end.Next one, and/or Is"), ["the", "end", "Next", "one", "and", "or", "Is"]);
    }

    #[test]
    fn other_alphabets_are_left_alone() {
        assert_eq!(
            found("say \u{43F}\u{440}\u{438}\u{432}\u{435}\u{442} or \u{65E5}\u{672C}\u{8A9E}"),
            ["say", "or"]
        );
        let russian = words("say \u{43F}\u{440}\u{438}\u{432}\u{435}\u{442}", Script::Cyrillic);
        assert_eq!(russian.len(), 1);
        assert_eq!(russian[0].bytes, 4..16);
    }
}
