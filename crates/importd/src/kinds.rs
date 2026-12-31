//! What a file is, by its name, and what can be read from its first bytes: an
//! image's size, and whether a PDF is one.

pub use protocol::import::kind_of;

/// Whether a file starting with `head` is a PDF: `%PDF-` in its first 1,024
/// bytes, where readers look for it (some writers put junk before it).
pub fn is_pdf(head: &[u8]) -> bool {
    head[..head.len().min(1024)].windows(5).any(|w| w == b"%PDF-")
}

/// A text file's format: Markdown for `.md`, XML for `.opml` (a subscription
/// list, which Feeds offers to import), plain otherwise.
pub fn text_format(name: &str) -> &'static str {
    match extension(name).as_str() {
        "md" | "markdown" => "markdown",
        "opml" => "xml",
        _ => "plain",
    }
}

/// What the text file `bytes` says, however it was saved: as UTF-8, as UTF-16 (Excel's
/// "Unicode text"), or as Windows' Western European text, which older programs still write.
pub fn any_text(bytes: &[u8]) -> Result<String, String> {
    let wide = |of: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes[2..].as_chunks::<2>().0.iter().map(|b| of(*b)).collect();
        String::from_utf16_lossy(&units)
    };
    let text = match bytes {
        [0xff, 0xfe, ..] => wide(u16::from_le_bytes),
        [0xfe, 0xff, ..] => wide(u16::from_be_bytes),
        _ => match std::str::from_utf8(bytes) {
            Ok(t) => t.strip_prefix('\u{feff}').unwrap_or(t).to_owned(),
            Err(_) => bytes.iter().map(|&b| western(b)).collect(),
        },
    };
    if text.chars().any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r')) {
        return Err("it isn't a text file".to_owned());
    }
    Ok(text)
}

/// The character `b` is in Windows-1252. (The five it has none for stay controls.)
fn western(b: u8) -> char {
    const FROM_80: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}',
        '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
    ];
    if (0x80..0xa0).contains(&b) { FROM_80[b as usize - 0x80] } else { b as char }
}

/// An image's MIME type, by its extension.
pub fn image_type(name: &str) -> Option<&'static str> {
    Some(match extension(name).as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "heic" | "heif" => "image/heic",
        "webp" => "image/webp",
        _ => return None,
    })
}

/// A video's MIME type, as a `Video` says it, by its extension.
pub fn video_type(name: &str) -> &'static str {
    if extension(name) == "mkv" { "video/x-matroska" } else { "video/mp4" }
}

/// The file's name without its extension: a title.
pub fn stem(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((s, _)) if !s.is_empty() => s,
        _ => name,
    }
}

fn extension(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

/// How many of an image's first bytes [`image_size`] wants (a JPEG's size can come
/// after its EXIF data and thumbnail).
pub const HEAD_BYTES: usize = 256 * 1024;

/// An image's width and height, from its first bytes: PNG, GIF, JPEG and WebP.
pub fn image_size(head: &[u8]) -> Option<(u32, u32)> {
    let be16 = |i: usize| head.get(i..i + 2).map(|b| u16::from_be_bytes([b[0], b[1]]) as u32);
    let be32 = |i: usize| head.get(i..i + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    let le16 = |i: usize| head.get(i..i + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as u32);
    let le24 = |i: usize| head.get(i..i + 3).map(|b| b[0] as u32 | (b[1] as u32) << 8 | (b[2] as u32) << 16);
    if head.starts_with(b"\x89PNG\r\n\x1a\n") && head.get(12..16) == Some(b"IHDR") {
        return Some((be32(16)?, be32(20)?));
    }
    if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        return Some((le16(6)?, le16(8)?));
    }
    if head.starts_with(b"RIFF") && head.get(8..12) == Some(b"WEBP") {
        return match head.get(12..16)? {
            b"VP8X" => Some((le24(24)? + 1, le24(27)? + 1)),
            b"VP8 " => Some((le16(26)? & 0x3fff, le16(28)? & 0x3fff)),
            b"VP8L" => {
                let b = head.get(21..25)?;
                let bits = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
            }
            _ => None,
        };
    }
    if head.starts_with(&[0xff, 0xd8]) {
        // Walk the segments to a start-of-frame marker, which holds the size.
        let mut i = 2;
        while i + 4 <= head.len() {
            if head[i] != 0xff {
                return None;
            }
            let marker = head[i + 1];
            if marker == 0xff {
                i += 1; // padding
                continue;
            }
            let len = be16(i + 2)? as usize;
            let sof = matches!(marker, 0xc0..=0xcf) && !matches!(marker, 0xc4 | 0xc8 | 0xcc);
            if sof {
                return Some((be16(i + 7)?, be16(i + 5)?));
            }
            i += 2 + len;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use protocol::import::Kind;

    use super::*;

    #[test]
    fn files_are_known_by_their_extension() {
        assert_eq!(kind_of("Notes.MD"), Kind::Text);
        assert_eq!(kind_of("a.txt"), Kind::Text);
        assert_eq!(kind_of("Subscriptions.OPML"), Kind::Text);
        assert_eq!(text_format("Subscriptions.opml"), "xml");
        assert_eq!(kind_of("IMG_0001.JPG"), Kind::Image);
        assert_eq!(kind_of("song.flac"), Kind::Audio);
        assert_eq!(kind_of("Manual.PDF"), Kind::Pdf);
        assert_eq!(kind_of("Holiday.MOV"), Kind::Video);
        assert_eq!(kind_of("song.m4a"), Kind::Audio, "not a video");
        assert_eq!(video_type("a.mkv"), "video/x-matroska");
        assert_eq!(video_type("a.m4v"), "video/mp4");
        assert_eq!(kind_of("Budget.CSV"), Kind::Table);
        assert_eq!(kind_of("Budget.XLSX"), Kind::Excel);
        assert_eq!(kind_of("archive.zip"), Kind::Other);
        assert_eq!(kind_of("README"), Kind::Other);
        assert_eq!(text_format("x.markdown"), "markdown");
        assert_eq!(text_format("x.txt"), "plain");
        assert_eq!(image_type("x.jpeg"), Some("image/jpeg"));
        assert_eq!(stem("holiday.photo.png"), "holiday.photo");
        assert_eq!(stem(".hidden"), ".hidden");
    }

    #[test]
    fn a_pdf_is_known_by_its_header() {
        assert!(is_pdf(b"%PDF-1.7\n"));
        assert!(is_pdf(b"\xef\xbb\xbf junk first %PDF-1.4"));
        assert!(!is_pdf(b"%PDF"), "cut short");
        assert!(!is_pdf(b"PK\x03\x04 a zip"));
        let late = [vec![b' '; 1020], b"%PDF-1.4".to_vec()].concat();
        assert!(!is_pdf(&late), "past the first 1,024 bytes");
    }

    #[test]
    fn image_sizes_come_from_their_headers() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend(640u32.to_be_bytes());
        png.extend(480u32.to_be_bytes());
        assert_eq!(image_size(&png), Some((640, 480)));
        assert_eq!(image_size(b"GIF89a\x20\x03\x58\x02"), Some((800, 600)));
        // A JPEG: SOI, an APP0 segment, then SOF0 (precision, height 300, width 400).
        let jpeg =
            [0xff, 0xd8, 0xff, 0xe0, 0, 4, 0, 0, 0xff, 0xc0, 0, 11, 8, 0x01, 0x2c, 0x01, 0x90, 3, 0, 0, 0];
        assert_eq!(image_size(&jpeg), Some((400, 300)));
        let mut webp = b"RIFF\0\0\0\0WEBPVP8X\0\0\0\0\0\0\0\0".to_vec();
        webp.extend([0x1f, 0x03, 0x00, 0x57, 0x02, 0x00]); // 800 × 600, less one each
        assert_eq!(image_size(&webp), Some((800, 600)));
        assert_eq!(image_size(b"not an image"), None);
        assert_eq!(image_size(&[0xff, 0xd8, 0xff]), None, "cut short");
    }

    #[test]
    fn text_is_read_however_it_was_saved() {
        let read = |b: &[u8]| any_text(b).unwrap();
        assert_eq!(read("Café,£4".as_bytes()), "Café,£4");
        assert_eq!(read(b"\xef\xbb\xbfa,b"), "a,b");
        assert_eq!(read(b"Caf\xe9,\x804,\x93hi\x94"), "Café,€4,“hi”");
        let wide =
            |of: fn(u16) -> [u8; 2]| "\u{feff}é\t1\r\n".encode_utf16().flat_map(of).collect::<Vec<_>>();
        assert_eq!(read(&wide(u16::to_le_bytes)), "é\t1\r\n");
        assert_eq!(read(&wide(u16::to_be_bytes)), "é\t1\r\n");
        assert_eq!(read(b""), "");
        for not in [&b"PK\x03\x04"[..], b"a\0b", b"\x89PNG\r\n\x1a\n", b"\x81"] {
            assert!(any_text(not).is_err(), "{not:?}");
        }
    }
}
