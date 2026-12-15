//! Cutting text into pieces to make one after another, for a `stream`ed `speak`.
//!
//! The runtime makes a whole file per run and loads the model each time, so a
//! piece is a sentence or a few: the first is the first sentence alone (to be
//! heard soon), and each later one is at least as long as the one before, up to
//! [`LONGEST`], so making the next tends to take no longer than hearing this one.
//! A sentence longer than [`LONGEST`] is cut at a comma, else between words.

/// The longest piece, in bytes, unless a word is longer.
pub const LONGEST: usize = 400;

/// The shortest a piece after the first grows to, in bytes, when there's enough.
pub const SHORTEST_LATER: usize = 80;

/// Words that end in a full stop without ending the sentence.
const ABBREVIATIONS: &[&str] =
    &["mr", "mrs", "ms", "dr", "st", "jr", "sr", "vs", "etc", "e.g", "i.e", "no", "prof", "mt", "approx"];

/// `text`'s pieces, on one line each, in order. None for text that's all space.
pub fn pieces(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for sentence in sentences(text).into_iter().flat_map(cut_long) {
        let want = match out.len() {
            0 => 0,
            1 => SHORTEST_LATER,
            n => out[n - 1].len().max(SHORTEST_LATER),
        };
        let later = out.len() > 1;
        match out.last_mut() {
            // The first piece stays one sentence; a later one takes the next
            // sentence while it's short of what it wants and there's room.
            Some(last) if later && last.len() < want && last.len() + 1 + sentence.len() <= LONGEST => {
                last.push(' ');
                last.push_str(&sentence);
            }
            _ => out.push(sentence),
        }
    }
    out
}

/// `text`'s sentences, its runs of space made single spaces.
fn sentences(text: &str) -> Vec<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut out = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for (i, w) in words.iter().enumerate() {
        current.push(w);
        if i + 1 < words.len() && ends_sentence(w) {
            out.push(current.join(" "));
            current.clear();
        }
    }
    if !current.is_empty() {
        out.push(current.join(" "));
    }
    out
}

/// Whether a sentence ends with `word` (one followed by space).
fn ends_sentence(word: &str) -> bool {
    // Closing quotes and brackets after the stop belong to the sentence.
    let w = word.trim_end_matches(['"', '\'', '”', '’', ')', ']']);
    let Some(last) = w.chars().last() else { return false };
    match last {
        '!' | '?' | ';' | '…' => true,
        // "Mr." and "e.g." don't end one; nor does a lone initial ("J."), nor "3." in a list's "1. 2. 3." if
        // short, which reads fine either way.
        '.' => {
            let stem = w.trim_end_matches('.').trim_start_matches(['"', '\'', '“', '‘', '(', '[']);
            let lower = stem.to_lowercase();
            !(ABBREVIATIONS.contains(&lower.as_str())
                || stem.chars().count() == 1 && stem.chars().all(char::is_alphabetic))
        }
        _ => false,
    }
}

/// `sentence`, cut into pieces of at most [`LONGEST`] bytes: at the last comma
/// (or colon or dash) that leaves the piece at least half full, else at the last
/// space before the limit. A single word longer than that stays whole.
fn cut_long(sentence: String) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = sentence.as_str();
    while rest.len() > LONGEST {
        let head = &rest[..floor_char_boundary(rest, LONGEST + 1)];
        let at_comma = head
            .rmatch_indices([',', ':', '—', '–'])
            .map(|(i, m)| i + m.len())
            .find(|&end| end >= LONGEST / 2 && head[end..].starts_with(' '));
        let cut = at_comma.or_else(|| head.rfind(' ').filter(|&i| i > 0));
        let Some(cut) = cut else {
            // One long word: up to the next space, or all of it.
            match rest.find(' ') {
                Some(i) => {
                    out.push(rest[..i].to_string());
                    rest = &rest[i + 1..];
                    continue;
                }
                None => break,
            }
        };
        out.push(rest[..cut].trim_end().to_string());
        rest = rest[cut..].trim_start();
    }
    if !rest.is_empty() {
        out.push(rest.to_string());
    }
    out
}

/// The largest char boundary in `s` at or below `i`.
fn floor_char_boundary(s: &str, i: usize) -> usize {
    let mut i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_piece_is_the_first_sentence() {
        let p = pieces(
            "Good afternoon. You have three new messages, and your backup finished at two fifteen. The weather today is sunny with a high of sixty two degrees.",
        );
        assert_eq!(p[0], "Good afternoon.");
        // The second sentence is short of SHORTEST_LATER, so it takes the third.
        assert_eq!(
            p[1],
            "You have three new messages, and your backup finished at two fifteen. The weather today is sunny with a high of sixty two degrees."
        );
        assert_eq!(p.len(), 2);
    }

    #[test]
    fn short_sentences_after_the_first_are_put_together() {
        let p = pieces("Hi. One. Two. Three. Four. Five.");
        assert_eq!(p, vec!["Hi.", "One. Two. Three. Four. Five."]);
        // Each later piece grows to at least the one before.
        let long =
            "This sentence is here to be a good deal longer than eighty bytes, so it is a piece alone.";
        let p = pieces(&format!(
            "Hi. {long} Short one. Another short one. And a third short one, which ends it."
        ));
        assert_eq!(p[1], long);
        assert!(p[2].len() >= long.len() || p.len() == 3, "{p:?}");
    }

    #[test]
    fn says_everything_once_in_order_on_one_line() {
        let text = "Hello   there!\nHow are you?  I'm \"fine.\" Really; truly… Done";
        let p = pieces(text);
        assert_eq!(p.join(" "), text.split_whitespace().collect::<Vec<_>>().join(" "));
        assert_eq!(p[0], "Hello there!");
        assert!(pieces("  \n ").is_empty());
        assert_eq!(pieces("no stop at the end"), vec!["no stop at the end"]);
    }

    #[test]
    fn abbreviations_and_initials_dont_end_a_sentence() {
        let p = pieces("Dr. Smith met J. R. Jones, e.g. at noon. Then they left.");
        assert_eq!(p[0], "Dr. Smith met J. R. Jones, e.g. at noon.");
        assert_eq!(p[1], "Then they left.");
    }

    #[test]
    fn a_long_sentence_is_cut_at_a_comma_else_between_words() {
        let clause = "and then it went on for a while without stopping at all";
        let long = std::iter::repeat_n(clause, 20).collect::<Vec<_>>().join(", ");
        let p = pieces(&long);
        assert!(p.len() > 1);
        assert!(p.iter().all(|x| x.len() <= LONGEST), "{p:?}");
        assert!(p[..p.len() - 1].iter().all(|x| x.ends_with(',')), "{p:?}");
        assert_eq!(p.join(" "), long);
        let words = "word ".repeat(200);
        let p = pieces(&words);
        assert!(p.iter().all(|x| x.len() <= LONGEST && !x.starts_with(' ') && !x.ends_with(' ')));
        assert_eq!(p.join(" "), words.trim());
        // One word longer than a piece stays whole.
        let huge = "x".repeat(LONGEST * 2);
        assert_eq!(pieces(&format!("{huge} y")), vec![huge, "y".to_string()]);
        // Cuts land between characters, never inside one.
        let wide = "é".repeat(LONGEST);
        assert_eq!(pieces(&wide).concat(), wide);
    }
}
