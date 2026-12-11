//! The HTML part of an email file (`.eml`, RFC 5322 with MIME), for tools that
//! replay real mail through the renderer. Small on purpose: headers (folded
//! lines joined), nested `multipart/*`, base64 and quoted-printable, and the
//! charsets mail mostly uses (UTF-8, ASCII, Latin-1, Windows-1252; anything
//! else is read as UTF-8 with bad bytes replaced).

/// The message's first `text/html` part as text, if it has one.
pub fn html_part(raw: &[u8]) -> Option<String> {
    part_html(raw, 0)
}

/// Parts in parts, at most this deep: a message nested deeper is broken.
const MAX_DEPTH: usize = 16;

fn part_html(raw: &[u8], depth: usize) -> Option<String> {
    if depth > MAX_DEPTH {
        return None;
    }
    let (headers, body) = split_head(raw);
    let content_type = header(&headers, "content-type").unwrap_or_else(|| "text/plain".into());
    let mime = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    if mime.starts_with("multipart/") {
        let boundary = param(&content_type, "boundary")?;
        return parts(body, &boundary).into_iter().find_map(|p| part_html(p, depth + 1));
    }
    if mime == "message/rfc822" {
        return part_html(body, depth + 1);
    }
    if mime != "text/html" {
        return None;
    }
    let encoding =
        header(&headers, "content-transfer-encoding").unwrap_or_default().trim().to_ascii_lowercase();
    let bytes = match encoding.as_str() {
        "base64" => unbase64(body),
        "quoted-printable" => unquote(body),
        _ => body.to_vec(),
    };
    Some(decode(&bytes, param(&content_type, "charset").as_deref().unwrap_or("utf-8")))
}

/// The header block (folded lines joined) and the body after the blank line.
fn split_head(raw: &[u8]) -> (Vec<(String, String)>, &[u8]) {
    let mut end = raw.len();
    let mut body = raw.len();
    let mut i = 0;
    while i < raw.len() {
        if raw[i..].starts_with(b"\r\n\r\n") {
            (end, body) = (i, i + 4);
            break;
        }
        if raw[i..].starts_with(b"\n\n") {
            (end, body) = (i, i + 2);
            break;
        }
        i += 1;
    }
    let text = String::from_utf8_lossy(&raw[..end]);
    let mut headers: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        if line.starts_with([' ', '\t']) {
            if let Some((_, v)) = headers.last_mut() {
                v.push(' ');
                v.push_str(line.trim());
            }
        } else if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }
    (headers, &raw[body.min(raw.len())..])
}

fn header(headers: &[(String, String)], name: &str) -> Option<String> {
    headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone())
}

/// A `; name=value` parameter of a header, unquoted.
fn param(value: &str, name: &str) -> Option<String> {
    value.split(';').skip(1).find_map(|p| {
        let (k, v) = p.split_once('=')?;
        k.trim().eq_ignore_ascii_case(name).then(|| v.trim().trim_matches('"').to_string())
    })
}

/// A multipart body's parts, between `--boundary` lines.
fn parts<'a>(body: &'a [u8], boundary: &str) -> Vec<&'a [u8]> {
    let delim = format!("--{boundary}");
    let delim = delim.as_bytes();
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    let mut line_start = 0;
    while line_start < body.len() {
        let line_end =
            body[line_start..].iter().position(|&b| b == b'\n').map_or(body.len(), |p| line_start + p + 1);
        let line = &body[line_start..line_end];
        if line.starts_with(delim) {
            if let Some(s) = start {
                // The line break before a boundary belongs to the boundary.
                let mut e = line_start;
                if e > s && body[e - 1] == b'\n' {
                    e -= 1;
                }
                if e > s && body[e - 1] == b'\r' {
                    e -= 1;
                }
                out.push(&body[s..e]);
            }
            if line[delim.len()..].starts_with(b"--") {
                return out;
            }
            start = Some(line_end);
        }
        line_start = line_end;
    }
    if let Some(s) = start {
        out.push(&body[s..]);
    }
    out
}

fn unbase64(body: &[u8]) -> Vec<u8> {
    let value = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    };
    let mut out = Vec::with_capacity(body.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for &c in body {
        if c == b'=' {
            break;
        }
        let Some(v) = value(c) else { continue };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

fn unquote(body: &[u8]) -> Vec<u8> {
    let hex = |c: u8| (c as char).to_digit(16);
    let mut out = Vec::with_capacity(body.len());
    let mut i = 0;
    while i < body.len() {
        if body[i] == b'=' {
            if body[i + 1..].starts_with(b"\r\n") {
                i += 3;
                continue;
            }
            if body[i + 1..].starts_with(b"\n") {
                i += 2;
                continue;
            }
            if let (Some(a), Some(b)) =
                (body.get(i + 1).and_then(|&c| hex(c)), body.get(i + 2).and_then(|&c| hex(c)))
            {
                out.push((a * 16 + b) as u8);
                i += 3;
                continue;
            }
        }
        out.push(body[i]);
        i += 1;
    }
    out
}

/// Windows-1252's characters for bytes 0x80 to 0x9F (Latin-1 has controls there).
const CP1252: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}',
    '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

fn decode(bytes: &[u8], charset: &str) -> String {
    match charset.to_ascii_lowercase().as_str() {
        "iso-8859-1" | "latin1" | "us-ascii" | "ascii" => bytes.iter().map(|&b| b as char).collect(),
        "windows-1252" | "cp1252" | "iso-8859-15" => bytes
            .iter()
            .map(|&b| if (0x80..0xa0).contains(&b) { CP1252[(b - 0x80) as usize] } else { b as char })
            .collect(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_html_message() {
        let m = b"From: a@example.com\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>Hi</p>";
        assert_eq!(html_part(m).as_deref(), Some("<p>Hi</p>"));
    }

    #[test]
    fn the_html_alternative_of_nested_parts() {
        let m = b"Content-Type: multipart/mixed;\n boundary=\"out\"\n\n--out\nContent-Type: multipart/alternative; boundary=in\n\n--in\nContent-Type: text/plain\n\nHi\n--in\nContent-Type: text/html; charset=\"ISO-8859-1\"\nContent-Transfer-Encoding: quoted-printable\n\n<p>Caf=E9 =\nau lait</p>\n--in--\n--out\nContent-Type: image/png\n\nxx\n--out--\n";
        assert_eq!(html_part(m).as_deref(), Some("<p>Café au lait</p>"));
    }

    #[test]
    fn base64_and_windows_1252() {
        // "<b>“x”</b>" in Windows-1252.
        let m = b"Content-Type: text/html; charset=windows-1252\nContent-Transfer-Encoding: base64\n\nPGI+k3iU\nPC9iPg==\n";
        assert_eq!(html_part(m).as_deref(), Some("<b>“x”</b>"));
    }

    #[test]
    fn no_html_part() {
        assert_eq!(html_part(b"Content-Type: text/plain\n\nHello"), None);
        assert_eq!(html_part(b"Subject: no body at all"), None);
    }
}
