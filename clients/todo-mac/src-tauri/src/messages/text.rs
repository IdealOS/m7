//! What a message says, from the forms macOS keeps it in, and whether it's a login code.

use std::io::Cursor;

/// The text in an archived `NSAttributedString` (Apple's old "typedstream" format), which is
/// often the only place a message's text is. The string comes first in it: the name of its
/// class, a few bytes, `+`, its length and its UTF-8.
pub fn from_archive(archive: &[u8]) -> Option<String> {
    let class = b"NSString";
    let at = archive.windows(class.len()).position(|w| w == class)? + class.len();
    let rest = &archive[at..];
    let plus = rest.iter().take(12).position(|&b| b == b'+')? + 1;
    let (&first, rest) = rest[plus..].split_first()?;
    let (len, rest) = match first {
        0x81 => (u16::from_le_bytes(rest.get(..2)?.try_into().ok()?).into(), &rest[2..]),
        0x82 => (u32::from_le_bytes(rest.get(..4)?.try_into().ok()?) as usize, &rest[4..]),
        n if n < 0x80 => (usize::from(n), rest),
        _ => return None,
    };
    String::from_utf8(rest.get(..len)?.to_vec()).ok()
}

/// Whether a message's `message_summary_info` says that parts of it were unsent.
pub fn has_unsent_parts(info: &[u8]) -> bool {
    let info = plist::Value::from_reader(Cursor::new(info)).ok();
    let parts = info.as_ref().and_then(|i| i.as_dictionary()?.get("rp")?.as_array());
    parts.is_some_and(|p| !p.is_empty())
}

/// Words that come with a one-time code. Lower case.
const CODE_WORDS: [&str; 24] = [
    "verification",
    "verify",
    "one-time",
    "one time",
    "passcode",
    "otp",
    "2fa",
    "two-factor",
    "two-step",
    "security code",
    "login code",
    "log-in code",
    "sign-in code",
    "sign in code",
    "access code",
    "authentication",
    "authenticate",
    "authorization code",
    "confirmation code",
    "code is",
    "your code",
    "is your",
    "código",
    "bestätigungscode",
];

/// Whether `text` looks like a message with a one-time code to sign in with. A few that
/// aren't are taken for one ("the door code is 4821"): better that than the other way round.
pub fn is_login_code(text: &str) -> bool {
    // The form for filling in by itself: `@example.com #123456` on the last line.
    let last = text.lines().last().unwrap_or_default();
    if last.starts_with('@') && last.contains(" #") {
        return true;
    }
    let lower = text.to_lowercase();
    has_code(text) && CODE_WORDS.iter().any(|w| lower.contains(w))
}

/// Whether `text` has something in it like `123456`, `123-456`, `123 456` or `G-123456`.
fn has_code(text: &str) -> bool {
    // These stay in a word, so that a price, a date, a time or a link isn't a code.
    let inside = |c: char| c.is_alphanumeric() || "-.,:/$€£+".contains(c);
    let words = text.split(|c| !inside(c)).map(|w| w.trim_matches(['-', '.', ',', ':']));
    let words: Vec<&str> = words.filter(|w| !w.is_empty()).collect();
    let digits = |w: &str| w.chars().filter(char::is_ascii_digit).count();
    let code = |w: &&str| {
        let plain = |c: char| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-';
        w.chars().all(plain) && (4..=8).contains(&digits(w)) && w.len() <= 10
    };
    let half = |w: &str| w.len() == 3 && digits(w) == 3;
    words.iter().any(code) || words.windows(2).any(|w| half(w[0]) && half(w[1]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Made by macOS itself, with `NSArchiver`.
    const SHORT: &[u8] = include_bytes!("short.typedstream");
    const LONG: &[u8] = include_bytes!("long.typedstream");

    #[test]
    fn the_text_of_an_archive_is_found() {
        assert_eq!(from_archive(SHORT).unwrap(), "Hello from a made-up friend 👋");
        assert_eq!(from_archive(LONG).unwrap(), "long ".repeat(60) + "é");
    }

    #[test]
    fn a_damaged_archive_is_no_text() {
        for n in 0..SHORT.len() {
            let text = from_archive(&SHORT[..n]);
            assert!(text.is_none_or(|t| t == "Hello from a made-up friend 👋"), "cut at {n}");
        }
        assert_eq!(from_archive(b"NSString\x01\x94\x84\x01+\x82\xff\xff\xff\xffabc"), None);
        assert_eq!(from_archive(b"NSString\x01\x94\x84\x01+\x02\xff\xfe"), None, "not UTF-8");
    }

    #[test]
    fn login_codes_are_told_from_talk() {
        for code in [
            "Your verification code is 482913",
            "G-482913 is your Google verification code.",
            "123-456 is your one-time passcode. Don't share it.",
            "Use 482 913 to verify your phone",
            "Your code: 4829",
            "482913\n\n@example.com #482913",
            "Tu código es 482913",
        ] {
            assert!(is_login_code(code), "{code}");
        }
        for talk in [
            "See you at 10:30 on 12/24/2026",
            "It cost $1200, can you verify?",
            "Call me on +15551234567 to verify",
            "I can't find the verification code",
            "Party of 1200 people!",
            "https://example.com/verify/482913",
            "",
        ] {
            assert!(!is_login_code(talk), "{talk}");
        }
    }
}
