//! PDF text strings and dates.

use hayro::hayro_syntax::object::DateTime;

/// A text string from the PDF as a field: decoded, control characters dropped,
/// spaces trimmed; `None` when nothing is left.
pub fn field(bytes: &[u8]) -> Option<String> {
    let text: String = decode(bytes).chars().filter(|c| !c.is_control()).collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// Decode a PDF text string (PDF 32000-1, 7.9.2.2): UTF-16BE after a byte order
/// mark, UTF-8 after one (PDF 2.0), PDFDocEncoding otherwise. UTF-16LE with its
/// mark, which some writers produce, is read too.
pub fn decode(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        return utf16(rest, u16::from_be_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        return utf16(rest, u16::from_le_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    bytes.iter().map(|&b| pdf_doc(b)).collect()
}

fn utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> String {
    let units = bytes.as_chunks::<2>().0.iter().map(|&p| unit(p));
    let text: String = char::decode_utf16(units).map(|c| c.unwrap_or('\u{fffd}')).collect();
    // A language tag sits between two ESC characters: drop it.
    let mut out = String::with_capacity(text.len());
    let mut in_tag = false;
    for c in text.chars() {
        if c == '\u{1b}' {
            in_tag = !in_tag;
        } else if !in_tag {
            out.push(c);
        }
    }
    out
}

/// One byte of PDFDocEncoding (PDF 32000-1, Annex D): Latin-1, but for a few
/// accents below space and typographic marks in 0x80–0xA0.
fn pdf_doc(b: u8) -> char {
    const LOW: [char; 8] = ['˘', 'ˇ', 'ˆ', '˙', '˝', '˛', '˚', '˜'];
    const HIGH: [char; 31] = [
        '•', '†', '‡', '…', '—', '–', 'ƒ', '⁄', '‹', '›', '−', '‰', '„', '“', '”', '‘', '’', '‚', '™', 'ﬁ',
        'ﬂ', 'Ł', 'Œ', 'Š', 'Ÿ', 'Ž', 'ı', 'ł', 'œ', 'š', 'ž',
    ];
    match b {
        0x18..=0x1f => LOW[(b - 0x18) as usize],
        0x80..=0x9e => HIGH[(b - 0x80) as usize],
        0x7f | 0x9f | 0xad => '\u{fffd}',
        0xa0 => '€',
        _ => b as char,
    }
}

/// A PDF date as milliseconds since the Unix epoch, if it's a date at all.
pub fn date_ms(d: &DateTime) -> Option<i64> {
    let (y, m, day) = (i64::from(d.year), u32::from(d.month), u32::from(d.day));
    if !(1..=9999).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&day) {
        return None;
    }
    if d.hour > 23 || d.minute > 59 || d.second > 59 || d.utc_offset_minute > 59 {
        return None;
    }
    let days = days_from_civil(y, m, day);
    let hour = i64::from(d.utc_offset_hour);
    let offset = hour * 3600 + hour.signum() * i64::from(d.utc_offset_minute) * 60;
    let secs = days * 86_400 + i64::from(d.hour) * 3600 + i64::from(d.minute) * 60 + i64::from(d.second);
    Some((secs - offset) * 1000)
}

/// Days from 1970-01-01 to `y`-`m`-`d` (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = i64::from((m + 9) % 12);
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_strings_decode_in_each_encoding() {
        assert_eq!(decode(b"Plain"), "Plain");
        assert_eq!(decode(&[0xfe, 0xff, 0, b'H', 0x20, 0xac]), "H€");
        assert_eq!(decode(&[0xff, 0xfe, b'H', 0, 0xac, 0x20]), "H€", "UTF-16LE");
        assert_eq!(decode(&[0xef, 0xbb, 0xbf, 0xc3, 0xa9]), "é");
        assert_eq!(decode(&[0x93, b'n', b'd', 0x84, 0xe9, 0xa0]), "ﬁnd—é€");
        let tagged = [0xfe, 0xff, 0, 0x1b, 0, b'e', 0, b'n', 0, 0x1b, 0, b'H', 0, b'i'];
        assert_eq!(decode(&tagged), "Hi", "the language tag is dropped");
        assert_eq!(decode(&[0xfe, 0xff, 0xd8, 0x00]), "\u{fffd}", "a lone surrogate");
        assert_eq!(field(b"  \t\x07 "), None);
        assert_eq!(field(b" a\nb "), Some("ab".into()));
    }

    #[test]
    fn dates_are_utc_milliseconds() {
        let at = |year, month, day, hour, utc_offset_hour, utc_offset_minute| DateTime {
            year,
            month,
            day,
            hour,
            minute: 0,
            second: 0,
            utc_offset_hour,
            utc_offset_minute,
        };
        assert_eq!(date_ms(&at(1970, 1, 1, 0, 0, 0)), Some(0));
        assert_eq!(date_ms(&at(2024, 3, 1, 13, 1, 0)), Some(1_709_294_400_000));
        assert_eq!(date_ms(&at(2024, 2, 29, 19, -5, 30)), Some(1_709_253_000_000), "-05'30");
        assert_eq!(date_ms(&at(2024, 13, 1, 0, 0, 0)), None);
        assert_eq!(date_ms(&at(0, 1, 1, 0, 0, 0)), None);
    }
}
