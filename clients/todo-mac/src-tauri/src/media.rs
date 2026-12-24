//! What a file from the library is, by its first bytes, and what to call it. Only the
//! kinds listed here are shown or opened, whatever a document says of its file: a
//! program called a photo is refused, and nothing gets a name the Mac would run.

/// Bytes to give [`sniff`].
pub const HEAD: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Is {
    Picture,
    Pdf,
    Sound,
    Video,
}

/// A kind of file: what it is, its extension and its MIME type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Media {
    pub is: Is,
    pub ext: &'static str,
    pub mime: &'static str,
}

/// The kind of file that starts with `head`, if it's one this app knows. An MP4 with
/// only sound may say it's any MP4, so it's a video unless its brand says otherwise.
pub fn sniff(head: &[u8]) -> Option<Media> {
    let media = |is, ext, mime| Some(Media { is, ext, mime });
    let at = |from: usize, bytes: &[u8]| head.get(from..).is_some_and(|h| h.starts_with(bytes));
    if at(0, b"\xff\xd8\xff") {
        return media(Is::Picture, "jpg", "image/jpeg");
    }
    if at(0, b"\x89PNG\r\n\x1a\n") {
        return media(Is::Picture, "png", "image/png");
    }
    if at(0, b"GIF87a") || at(0, b"GIF89a") {
        return media(Is::Picture, "gif", "image/gif");
    }
    if at(0, b"RIFF") && at(8, b"WEBP") {
        return media(Is::Picture, "webp", "image/webp");
    }
    if at(0, b"II*\0") || at(0, b"MM\0*") {
        return media(Is::Picture, "tiff", "image/tiff");
    }
    if at(0, b"RIFF") && at(8, b"WAVE") {
        return media(Is::Sound, "wav", "audio/wav");
    }
    if at(0, b"FORM") && (at(8, b"AIFF") || at(8, b"AIFC")) {
        return media(Is::Sound, "aiff", "audio/aiff");
    }
    if at(0, b"fLaC") {
        return media(Is::Sound, "flac", "audio/flac");
    }
    if at(0, b"OggS") {
        return media(Is::Sound, "ogg", "audio/ogg");
    }
    if at(0, b"ID3") {
        return media(Is::Sound, "mp3", "audio/mpeg");
    }
    if at(0, b"\x1a\x45\xdf\xa3") {
        return media(Is::Video, "mkv", "video/x-matroska");
    }
    if at(0, b"\0\0\0\x01") || at(0, b"\0\0\x01") {
        return media(Is::Video, "h264", "video/h264");
    }
    if at(4, b"ftyp") {
        return match head.get(8..12)? {
            b"heic" | b"heix" | b"hevc" | b"mif1" | b"msf1" => media(Is::Picture, "heic", "image/heic"),
            b"avif" => media(Is::Picture, "avif", "image/avif"),
            b"M4A " | b"M4B " => media(Is::Sound, "m4a", "audio/mp4"),
            _ => media(Is::Video, "mp4", "video/mp4"),
        };
    }
    if let [0xff, second, ..] = head
        && second & 0xe0 == 0xe0
    {
        // An MPEG audio frame. Layer 0 is AAC's.
        return if second & 0x06 == 0 {
            media(Is::Sound, "aac", "audio/aac")
        } else {
            media(Is::Sound, "mp3", "audio/mpeg")
        };
    }
    // A PDF may have something before its header.
    if head.windows(5).any(|w| w == b"%PDF-") {
        return media(Is::Pdf, "pdf", "application/pdf");
    }
    None
}

/// Most characters of a title to put in a file's name.
const LONGEST: usize = 80;

/// A file's name: the document's `title`, made safe, and `ext`.
pub fn file_name(title: &str, ext: &str) -> String {
    let safe: String = title
        .chars()
        .map(|c| if c.is_control() || matches!(c, '/' | ':' | '\\') { ' ' } else { c })
        // Marks that turn the text around could make the extension look like another.
        .filter(|c| !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .take(LONGEST)
        .collect();
    let safe = safe.trim_start_matches(|c: char| c == '.' || c.is_whitespace()).trim_end();
    let dotted = format!(".{ext}");
    let stem = match safe.len().checked_sub(dotted.len()) {
        Some(at) if safe.is_char_boundary(at) && safe[at..].eq_ignore_ascii_case(&dotted) => &safe[..at],
        _ => safe,
    };
    let stem = stem.trim_end();
    format!("{}{dotted}", if stem.is_empty() { "Untitled" } else { stem })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_known_by_their_bytes() {
        let ext = |head: &[u8]| sniff(head).map(|m| m.ext);
        assert_eq!(ext(b"\xff\xd8\xff\xe0"), Some("jpg"));
        assert_eq!(ext(b"RIFF\0\0\0\0WEBPVP8 "), Some("webp"));
        assert_eq!(ext(b"RIFF\0\0\0\0WAVEfmt "), Some("wav"));
        assert_eq!(ext(b"\0\0\0\x20ftypM4A \0\0"), Some("m4a"));
        assert_eq!(ext(b"\0\0\0\x20ftypisom\0\0"), Some("mp4"));
        assert_eq!(ext(b"\xff\xfb\x90\x00"), Some("mp3"));
        assert_eq!(ext(b"\xff\xf1\x50\x80"), Some("aac"));
        assert_eq!(ext(b"\n%PDF-1.7\n"), Some("pdf"));
        // Programs, scripts, web pages and nothing at all.
        for no in [
            &b"\xcf\xfa\xed\xfe\x0c\0\0\x01"[..],
            b"\xca\xfe\xba\xbe",
            b"#!/bin/sh\n",
            b"<svg",
            b"<html",
            b"PK\x03\x04",
            b"",
        ] {
            assert_eq!(ext(no), None, "{no:?}");
        }
    }

    #[test]
    fn names_are_safe_and_end_in_the_right_extension() {
        assert_eq!(file_name("Lease 2026", "pdf"), "Lease 2026.pdf");
        assert_eq!(file_name("Lease.PDF", "pdf"), "Lease.pdf");
        assert_eq!(file_name("../../etc/passwd", "jpg"), "etc passwd.jpg");
        assert_eq!(file_name("AC/DC: Live\n", "mp3"), "AC DC  Live.mp3");
        assert_eq!(file_name("Run me.app", "pdf"), "Run me.app.pdf");
        assert_eq!(file_name("song\u{202e}3pm", "mp3"), "song3pm.mp3");
        assert_eq!(file_name(" .. ", "png"), "Untitled.png");
        assert_eq!(file_name("🧦", "heic"), "🧦.heic");
        assert!(file_name(&"é".repeat(300), "pdf").len() < 200);
    }
}
