//! Messages: Gmail's JSON for one (`format=full`) read into an `Email`
//! document's data, and an outbox `Email` written out as a plain-text message
//! to send.
//!
//! Mail is untrusted input. Nothing here runs or shows HTML: an HTML body is
//! only read into plain text for `text` when the message has no plain part, and
//! every field is bounded. The HTML itself isn't kept: nothing reads it, and it
//! was about nine tenths of a stored email.

use protocol::mail::MAX_BODY_BYTES;
use serde_json::{Map, Value, json};

const STANDARD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Bytes as base64: URL-safe without padding (`url`, as Gmail wants), or standard.
pub fn base64(bytes: &[u8], url: bool) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..=chunk.len() {
            let c = STANDARD[(n >> (18 - 6 * i) & 63) as usize];
            out.push(match (url, c) {
                (true, b'+') => '-',
                (true, b'/') => '_',
                _ => c as char,
            });
        }
        if !url {
            out.extend(std::iter::repeat_n('=', 3 - chunk.len()));
        }
    }
    out
}

/// Base64 of either alphabet, padded or not, back to bytes; None if it isn't.
pub fn unbase64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut n, mut bits) = (0u32, 0);
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\r' | b'\n' => continue,
            _ => return None,
        };
        n = n << 6 | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((n >> bits) as u8);
        }
    }
    Some(out)
}

fn header<'a>(part: &'a Value, name: &str) -> Option<&'a str> {
    part.get("headers")?
        .as_array()?
        .iter()
        .find(|h| h.get("name").and_then(Value::as_str).is_some_and(|n| n.eq_ignore_ascii_case(name)))?
        .get("value")?
        .as_str()
}

/// Text cut to at most `max` bytes, on a character boundary.
pub fn cut(text: &str, max: usize) -> (&str, bool) {
    if text.len() <= max {
        return (text, false);
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (&text[..end], true)
}

/// A part's bytes as text in its charset: UTF-8, or Latin-1 for the single-byte
/// Western ones mail still uses.
fn decode(bytes: &[u8], content_type: &str) -> String {
    let lower = content_type.to_ascii_lowercase();
    let single = ["iso-8859-1", "latin1", "windows-1252", "us-ascii", "iso-8859-15"];
    if single
        .iter()
        .any(|c| lower.contains(&format!("charset={c}")) || lower.contains(&format!("charset=\"{c}\"")))
    {
        bytes.iter().map(|&b| b as char).collect()
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// What the parts of a message hold.
#[derive(Default)]
struct Body {
    text: Option<String>,
    html: Option<String>,
    attachments: Vec<Value>,
    inline: Vec<Inline>,
    /// The first `text/calendar` part: a meeting invite (see ics.rs).
    calendar: Option<String>,
    /// Or its `attachmentId` and Content-Type, when Gmail left its bytes out.
    calendar_part: Option<(String, String)>,
}

/// A picture the HTML body shows by `cid:`: a part with a Content-ID.
#[derive(Debug, Clone, PartialEq)]
pub struct Inline {
    /// Its Content-ID, without the angle brackets.
    pub cid: String,
    pub mime: String,
    /// Its bytes, when Gmail sent them with the message.
    pub data: Option<Vec<u8>>,
    /// Or its `attachmentId`, to fetch them by.
    pub part: Option<String>,
}

/// The pictures [`Inline`] may be: those the compositor decodes.
const INLINE_TYPES: &[&str] = &["image/png", "image/jpeg", "image/gif", "image/webp"];

/// At most this many inline pictures are kept for a message.
const MAX_INLINE: usize = 32;

/// Part `part` as an inline picture, if it is one: an image with a Content-ID
/// not marked as an attachment.
fn inline_of(part: &Value, mime: &str) -> Option<Inline> {
    let cid = header(part, "Content-ID")?.trim().trim_start_matches('<').trim_end_matches('>').trim();
    let disposition = header(part, "Content-Disposition").unwrap_or("").trim_start().to_ascii_lowercase();
    if cid.is_empty()
        || cid.len() > 255
        || !INLINE_TYPES.contains(&mime)
        || disposition.starts_with("attachment")
    {
        return None;
    }
    let b = part.get("body");
    Some(Inline {
        cid: cid.to_owned(),
        mime: mime.to_owned(),
        data: b.and_then(|b| b.get("data")).and_then(Value::as_str).and_then(unbase64),
        part: b.and_then(|b| b.get("attachmentId")).and_then(Value::as_str).map(str::to_owned),
    })
}

/// Walk a part and its parts, taking the first plain and HTML bodies and every
/// attachment. Depth is bounded, so a hostile message can't recurse forever.
fn walk(part: &Value, body: &mut Body, depth: u32) {
    if depth > 16 {
        return;
    }
    let mime = part.get("mimeType").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
    let filename = part.get("filename").and_then(Value::as_str).unwrap_or("");
    let data = part.get("body").and_then(|b| b.get("data")).and_then(Value::as_str);
    // An invite's calendar. Gmail sends a part's bytes along only if it has no
    // filename, and Google Calendar names its own (invite.ics), so those are
    // fetched apart (see calendar_part).
    if mime == "text/calendar" && body.calendar.is_none() && body.calendar_part.is_none() {
        let kind = header(part, "Content-Type").unwrap_or("");
        let id = part.get("body").and_then(|b| b.get("attachmentId")).and_then(Value::as_str);
        if let Some(bytes) = data.and_then(unbase64) {
            body.calendar = Some(decode(&bytes, kind));
        } else if let Some(id) = id {
            body.calendar_part = Some((id.to_owned(), kind.to_owned()));
        }
    }
    if let Some(i) = inline_of(part, &mime) {
        if body.inline.len() < MAX_INLINE && (i.data.is_some() || i.part.is_some()) {
            body.inline.push(i);
        }
    } else if !filename.is_empty() {
        if body.attachments.len() < 100 {
            let b = part.get("body");
            let mut a = json!({"name": cut(filename, 255).0, "type": mime});
            if let Some(size) = b.and_then(|b| b.get("size")).and_then(Value::as_u64) {
                a["size"] = size.into();
            }
            if let Some(id) = b.and_then(|b| b.get("attachmentId")).and_then(Value::as_str) {
                a["part"] = id.into();
            }
            body.attachments.push(a);
        }
    } else if let Some(bytes) = data.and_then(unbase64) {
        let text = decode(&bytes, header(part, "Content-Type").unwrap_or(""));
        if mime == "text/plain" && body.text.is_none() {
            body.text = Some(text);
        } else if mime == "text/html" && body.html.is_none() {
            body.html = Some(text);
        }
    }
    for p in part.get("parts").and_then(Value::as_array).into_iter().flatten() {
        walk(p, body, depth + 1);
    }
}

/// Addresses from a header such as `Ada <ada@example.com>, "Lee, Bo" <bo@x.org>, c@y.net`.
pub fn addresses(header: &str) -> Vec<Value> {
    let mut out = Vec::new();
    let (mut item, mut quoted, mut angle) = (String::new(), false, false);
    let mut push = |item: &str| {
        let item = item.trim();
        if item.is_empty() || out.len() >= 200 {
            return;
        }
        let (name, address) = match (item.rfind('<'), item.rfind('>')) {
            (Some(l), Some(r)) if l < r => (item[..l].trim().trim_matches('"').trim(), item[l + 1..r].trim()),
            _ => ("", item.trim_matches('"')),
        };
        if address.contains('@') {
            let mut a = json!({"address": cut(address, 320).0});
            if !name.is_empty() && name != address {
                a["name"] = cut(name, 200).0.into();
            }
            out.push(a);
        }
    };
    for c in header.chars() {
        match c {
            '"' if !angle => quoted = !quoted,
            '<' if !quoted => angle = true,
            '>' if !quoted => angle = false,
            ',' if !quoted && !angle => {
                push(&item);
                item.clear();
                continue;
            }
            _ => {}
        }
        item.push(c);
    }
    push(&item);
    out
}

/// An HTML entity's character (the common named ones, and numbers).
fn entity(name: &str) -> Option<char> {
    if let Some(num) = name.strip_prefix('#') {
        let n = match num.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => num.parse().ok()?,
        };
        return char::from_u32(n);
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        "ndash" => '–',
        "mdash" => '—',
        "hellip" => '…',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "euro" => '€',
        "pound" => '£',
        "middot" => '·',
        "bull" => '•',
        "eacute" => 'é',
        "egrave" => 'è',
        "ecirc" => 'ê',
        "agrave" => 'à',
        "aacute" => 'á',
        "iacute" => 'í',
        "oacute" => 'ó',
        "uacute" => 'ú',
        "ccedil" => 'ç',
        "ntilde" => 'ñ',
        "auml" => 'ä',
        "ouml" => 'ö',
        "uuml" => 'ü',
        "szlig" => 'ß',
        "Eacute" => 'É',
        _ => return None,
    })
}

/// Text with its HTML entities (`&amp;`, `&#39;`) as characters.
pub fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest[1..].find(';').map(|e| e + 1).filter(|&e| e <= 10);
        match end.and_then(|e| entity(&rest[1..e]).map(|c| (c, e))) {
            Some((c, e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// What HTML reads as in plain text: tags dropped (with what's in `script`,
/// `style`, `head` and `title`), blocks on lines of their own, list items
/// bulleted, entities decoded, runs of spaces and blank lines squeezed.
pub fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 2);
    let mut rest = html;
    let mut hidden: Option<String> = None;
    while let Some(lt) = rest.find('<') {
        if hidden.is_none() {
            out.push_str(&rest[..lt]);
        }
        let Some(gt) = rest[lt..].find('>').map(|g| lt + g) else { break };
        let tag = &rest[lt + 1..gt];
        rest = &rest[gt + 1..];
        if tag.starts_with("!--") {
            // A comment: skip to its end, which may hold a '>'.
            if let Some(end) = rest.find("-->").filter(|_| !tag.ends_with("--")) {
                rest = &rest[end + 3..];
            }
            continue;
        }
        let closing = tag.starts_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        if let Some(h) = &hidden {
            if closing && &name == h {
                hidden = None;
            }
            continue;
        }
        match name.as_str() {
            "script" | "style" | "head" | "title" if !closing => hidden = Some(name),
            "br" => out.push('\n'),
            "li" if !closing => out.push_str("\n• "),
            "p" | "div" | "tr" | "ul" | "ol" | "table" | "blockquote" | "h1" | "h2" | "h3" | "h4" | "h5"
            | "h6" | "hr" | "section" | "article" | "header" | "footer" => out.push('\n'),
            "td" | "th" if closing => out.push(' '),
            _ => {}
        }
    }
    if hidden.is_none() {
        out.push_str(rest);
    }
    let text = unescape(&out);
    // Squeeze: spaces within a line, at most one blank line in a row.
    let mut squeezed = String::with_capacity(text.len());
    let mut blank = 0;
    for line in text.lines() {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            blank += 1;
            if blank > 1 || squeezed.is_empty() {
                continue;
            }
        } else {
            blank = 0;
        }
        squeezed.push_str(&line);
        squeezed.push('\n');
    }
    squeezed.trim_end().to_owned()
}

/// A Gmail message's HTML body (`format=full`), if it has one.
pub fn html_body(msg: &Value) -> Option<String> {
    let mut body = Body::default();
    walk(msg.get("payload")?, &mut body, 0);
    body.html
}

/// The pictures a Gmail message's HTML body may show by `cid:`.
pub fn inline_images(msg: &Value) -> Vec<Inline> {
    let mut body = Body::default();
    if let Some(p) = msg.get("payload") {
        walk(p, &mut body, 0);
    }
    body.inline
}

/// A Gmail message's attachments, as an `Email` keeps them (`{name, type,
/// size, part}`), in the same order: index `i` here is index `i` there.
pub fn attachments(msg: &Value) -> Vec<Value> {
    let mut body = Body::default();
    if let Some(p) = msg.get("payload") {
        walk(p, &mut body, 0);
    }
    body.attachments
}

/// The `attachmentId` and Content-Type of a Gmail message's invite, if it has
/// one whose bytes Gmail left out: [`email_from`] can't read that one, so its
/// bytes are fetched and read with [`invite_from`].
pub fn calendar_part(msg: &Value) -> Option<(String, String)> {
    let mut body = Body::default();
    walk(msg.get("payload")?, &mut body, 0);
    body.calendar_part
}

/// An `Email`'s `invite` from a calendar part's bytes and Content-Type.
pub fn invite_from(bytes: &[u8], content_type: &str) -> Option<Value> {
    crate::ics::invite_from(&decode(bytes, content_type)).map(Into::into)
}

/// An `Email` document's data for a Gmail message (`format=full`), or None if
/// it isn't one.
pub fn email_from(msg: &Value) -> Option<Map<String, Value>> {
    let id = msg.get("id")?.as_str()?;
    let thread = msg.get("threadId")?.as_str()?;
    let payload = msg.get("payload")?;
    let labels: Vec<String> = msg
        .get("labelIds")
        .and_then(Value::as_array)
        .map(|l| l.iter().filter_map(|x| x.as_str().map(str::to_owned)).take(100).collect())
        .unwrap_or_default();
    let date = msg.get("internalDate").and_then(|d| d.as_str()?.parse::<i64>().ok()).unwrap_or(0);
    let mut body = Body::default();
    walk(payload, &mut body, 0);

    let from = header(payload, "From").map(addresses).and_then(|a| a.into_iter().next());
    let mut data = Map::new();
    data.insert("gmailId".into(), id.into());
    data.insert("threadId".into(), thread.into());
    data.insert(
        "from".into(),
        from.unwrap_or_else(|| json!({"address": header(payload, "From").map_or("", |f| cut(f, 320).0)})),
    );
    data.insert("date".into(), date.into());
    for (field, name) in [("to", "To"), ("cc", "Cc"), ("bcc", "Bcc")] {
        let list = header(payload, name).map(addresses).unwrap_or_default();
        if !list.is_empty() {
            data.insert(field.into(), list.into());
        }
    }
    for (field, name) in [("subject", "Subject"), ("messageId", "Message-ID"), ("inReplyTo", "In-Reply-To")] {
        if let Some(v) = header(payload, name) {
            data.insert(field.into(), cut(v.trim(), 2000).0.into());
        }
    }
    if let Some(s) = msg.get("snippet").and_then(Value::as_str) {
        let one_line = unescape(s).split_whitespace().collect::<Vec<_>>().join(" ");
        data.insert("snippet".into(), cut(&one_line, 500).0.into());
    }
    let mut truncated = false;
    let text = body.text.clone().or_else(|| body.html.as_deref().map(html_to_text));
    if let Some(text) = text {
        let (t, cut_off) = cut(&text, MAX_BODY_BYTES);
        truncated |= cut_off;
        data.insert("text".into(), t.into());
    }
    if truncated {
        data.insert("truncated".into(), true.into());
    }
    if !body.attachments.is_empty() {
        data.insert("attachments".into(), body.attachments.into());
    }
    if let Some(invite) = body.calendar.as_deref().and_then(crate::ics::invite_from) {
        data.insert("invite".into(), invite.into());
    }
    data.insert("read".into(), (!labels.iter().any(|l| l == "UNREAD")).into());
    data.insert("labels".into(), labels.into());
    Some(data)
}

/// An email address, with the name shown for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    pub name: Option<String>,
    pub address: String,
}

/// Whether `a` can go in a header as it is: one `@` with something either side,
/// no spaces, controls or characters that would end the address.
pub fn address_ok(a: &Address) -> bool {
    let at = a.address.find('@');
    a.address.len() <= 320
        && at.is_some_and(|i| i > 0 && i + 1 < a.address.len())
        && !a.address.chars().any(|c| c.is_whitespace() || c.is_control() || "<>,\"".contains(c))
        && a.name.as_deref().is_none_or(|n| n.len() <= 200)
}

/// A plain-text message to send, with any files: what an outbox `Email` holds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outgoing {
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub subject: String,
    pub text: String,
    pub attachments: Vec<OutAttachment>,
}

/// A file sent with a message: `{name, type, blob: {"$blob": hash}}` in an
/// outbox `Email`'s `attachments` (the Mail app puts pasted pictures and files
/// there). Its bytes are read from db just before it's sent.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OutAttachment {
    pub name: String,
    pub mime: String,
    /// The blob's SHA-256.
    pub blob: String,
    /// Its bytes, once read.
    pub bytes: Vec<u8>,
}

/// Most files sent with one message.
pub const MAX_OUT_ATTACHMENTS: usize = 20;

/// Most bytes of files sent with one message: Gmail takes 25 MB.
pub const MAX_OUT_BYTES: usize = 25 * 1000 * 1000;

impl OutAttachment {
    /// An outbox email's `attachments` item, or what's wrong with it.
    fn from_value(v: &Value) -> Result<OutAttachment, String> {
        let blob = v.get("blob").and_then(|b| b.get("$blob")).and_then(Value::as_str).unwrap_or("");
        if blob.len() != 64 || !blob.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            return Err("an attachment has no file".into());
        }
        let name: String = v
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .chars()
            .filter(|c| !c.is_control() && !"/\\".contains(*c))
            .take(200)
            .collect();
        let name = if name.trim().is_empty() { "attachment".to_owned() } else { name.trim().to_owned() };
        let mime = v.get("type").and_then(Value::as_str).unwrap_or("");
        let ok = |s: &str| {
            !s.is_empty()
                && s.len() <= 100
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b))
        };
        let mime = match mime.split_once('/') {
            Some((a, b)) if ok(a) && ok(b) => mime.to_ascii_lowercase(),
            _ => "application/octet-stream".to_owned(),
        };
        Ok(OutAttachment { name, mime, blob: blob.to_owned(), bytes: Vec::new() })
    }
}

impl Outgoing {
    /// An outbox `Email`'s message, or what's wrong with it: someone to send to,
    /// every address one, and sane sizes.
    pub fn from_email(data: &Map<String, Value>) -> Result<Outgoing, String> {
        let list = |key: &str| -> Result<Vec<Address>, String> {
            let Some(items) = data.get(key) else { return Ok(Vec::new()) };
            let items = items.as_array().ok_or(format!("{key} isn't a list of addresses"))?;
            items
                .iter()
                .map(|a| {
                    let address = a.get("address").and_then(Value::as_str).unwrap_or("").trim().to_owned();
                    let name = a
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|n| !n.is_empty())
                        .map(str::to_owned);
                    let a = Address { name, address };
                    if address_ok(&a) { Ok(a) } else { Err(format!("“{}” isn't an address", a.address)) }
                })
                .collect()
        };
        let o = Outgoing {
            to: list("to")?,
            cc: list("cc")?,
            bcc: list("bcc")?,
            subject: data.get("subject").and_then(Value::as_str).unwrap_or("").to_owned(),
            text: data.get("text").and_then(Value::as_str).unwrap_or("").to_owned(),
            attachments: match data.get("attachments") {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Array(items)) if items.len() <= MAX_OUT_ATTACHMENTS => {
                    items.iter().map(OutAttachment::from_value).collect::<Result<_, _>>()?
                }
                Some(Value::Array(_)) => {
                    return Err(format!("at most {MAX_OUT_ATTACHMENTS} files can be sent at once"));
                }
                Some(_) => return Err("attachments isn't a list".into()),
            },
        };
        let count = o.to.len() + o.cc.len() + o.bcc.len();
        if count == 0 {
            return Err("nobody to send it to".into());
        }
        if count > 100 {
            return Err("too many people to send it to".into());
        }
        if o.subject.len() > 1000 || o.text.len() > 1024 * 1024 {
            return Err("too long to send".into());
        }
        Ok(o)
    }
}

/// A header value as ASCII: as it is if it already is, or an RFC 2047 encoded
/// word (`=?UTF-8?B?...?=`). Line breaks are dropped, so it can't add headers.
fn encode_word(text: &str) -> String {
    let text: String = text.chars().filter(|c| *c != '\r' && *c != '\n').collect();
    if text.is_ascii() { text } else { format!("=?UTF-8?B?{}?=", base64(text.as_bytes(), false)) }
}

fn address(a: &Address) -> String {
    let addr: String = a.address.chars().filter(|c| !c.is_control() && !"<>,\"".contains(*c)).collect();
    match a.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
        Some(name) if name.is_ascii() => {
            let name: String = name.chars().filter(|c| !c.is_control() && *c != '"' && *c != '\\').collect();
            format!("\"{name}\" <{addr}>")
        }
        Some(name) => format!("{} <{addr}>", encode_word(name)),
        None => addr,
    }
}

/// What a reply answers: the email's Message-ID and its own references, for
/// the reply's headers, and its subject.
pub struct Answering {
    pub message_id: String,
    pub references: String,
    pub subject: String,
}

/// The subject of a reply to `subject`: `Re: ` before it, once.
pub fn reply_subject(subject: &str) -> String {
    let s = subject.trim();
    if s.len() >= 3 && s[..3].eq_ignore_ascii_case("re:") { s.to_owned() } else { format!("Re: {s}") }
}

/// An RFC 5322 message from `from` with `p`'s addresses, subject and text,
/// answering `answering` if given, with Message-ID `message_id` (so a send cut
/// short can be found again). The body is UTF-8 in base64, in lines of 76; with
/// attachments (their bytes read), it's `multipart/mixed`: the text, then each.
pub fn compose(
    from: &str,
    p: &Outgoing,
    answering: Option<&Answering>,
    date: &str,
    message_id: &str,
) -> Vec<u8> {
    let mut m = String::new();
    let line = |m: &mut String, name: &str, value: &str| {
        m.push_str(name);
        m.push_str(": ");
        m.push_str(value);
        m.push_str("\r\n");
    };
    line(&mut m, "From", &address(&Address { name: None, address: from.to_owned() }));
    for (name, list) in [("To", &p.to), ("Cc", &p.cc), ("Bcc", &p.bcc)] {
        if !list.is_empty() {
            line(&mut m, name, &list.iter().map(address).collect::<Vec<_>>().join(", "));
        }
    }
    let subject = match answering {
        Some(a) if p.subject.trim().is_empty() => reply_subject(&a.subject),
        _ => p.subject.clone(),
    };
    line(&mut m, "Subject", &encode_word(&subject));
    line(&mut m, "Date", date);
    line(&mut m, "Message-ID", &encode_word(message_id));
    if let Some(a) = answering {
        let id = encode_word(&a.message_id);
        line(&mut m, "In-Reply-To", &id);
        let refs = encode_word(&a.references);
        let refs = if refs.trim().is_empty() { id } else { format!("{} {id}", refs.trim()) };
        line(&mut m, "References", &refs);
    }
    line(&mut m, "MIME-Version", "1.0");
    let text = p.text.replace("\r\n", "\n").replace('\n', "\r\n");
    if p.attachments.is_empty() {
        line(&mut m, "Content-Type", "text/plain; charset=UTF-8");
        line(&mut m, "Content-Transfer-Encoding", "base64");
        m.push_str("\r\n");
        base64_lines(&mut m, text.as_bytes());
        return m.into_bytes();
    }
    // Base64 never holds "=_", so no part can end the message early.
    let id: String = message_id.chars().filter(char::is_ascii_alphanumeric).take(40).collect();
    let boundary = format!("=_idealos_{id}");
    line(&mut m, "Content-Type", &format!("multipart/mixed; boundary=\"{boundary}\""));
    m.push_str("\r\n");
    m.push_str(&format!("--{boundary}\r\n"));
    line(&mut m, "Content-Type", "text/plain; charset=UTF-8");
    line(&mut m, "Content-Transfer-Encoding", "base64");
    m.push_str("\r\n");
    base64_lines(&mut m, text.as_bytes());
    for a in &p.attachments {
        m.push_str(&format!("--{boundary}\r\n"));
        line(&mut m, "Content-Type", &format!("{}; {}", a.mime, name_param("name", &a.name)));
        line(&mut m, "Content-Disposition", &format!("attachment; {}", name_param("filename", &a.name)));
        line(&mut m, "Content-Transfer-Encoding", "base64");
        m.push_str("\r\n");
        base64_lines(&mut m, &a.bytes);
    }
    m.push_str(&format!("--{boundary}--\r\n"));
    m.into_bytes()
}

/// `bytes` as base64, in lines of 76, each ended.
fn base64_lines(m: &mut String, bytes: &[u8]) {
    let body = base64(bytes, false);
    for chunk in body.as_bytes().chunks(76) {
        m.push_str(std::str::from_utf8(chunk).expect("base64 is ASCII"));
        m.push_str("\r\n");
    }
}

/// A file's name as header parameter `key`: `key="..."` if it's plain ASCII,
/// else RFC 2231's `key*=UTF-8''...` with each other byte as `%XX`.
fn name_param(key: &str, name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    if name.is_ascii() && !name.contains(['"', '\\']) {
        return format!("{key}=\"{name}\"");
    }
    let mut out = format!("{key}*=UTF-8''");
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A time as an RFC 5322 date in UTC: `Mon, 30 Nov 2026 09:00:00 +0000`.
pub fn rfc5322_date(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let weekday = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][days.rem_euclid(7) as usize];
    let months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!(
        "{weekday}, {day:02} {} {year} {:02}:{:02}:{:02} +0000",
        months[(month - 1) as usize],
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips_in_both_alphabets() {
        for (bytes, std, url) in [
            (&b""[..], "", ""),
            (b"f", "Zg==", "Zg"),
            (b"fo", "Zm8=", "Zm8"),
            (b"foo", "Zm9v", "Zm9v"),
            (b"\xfb\xff", "+/8=", "-_8"),
        ] {
            assert_eq!(base64(bytes, false), std);
            assert_eq!(base64(bytes, true), url);
            assert_eq!(unbase64(std).unwrap(), bytes);
            assert_eq!(unbase64(url).unwrap(), bytes);
        }
        assert_eq!(unbase64("a b"), None);
    }

    #[test]
    fn address_headers_split_on_commas_outside_quotes_and_angles() {
        let list = addresses(
            r#"Ada Lovelace <ada@example.com>, "Lee, Bo" <bo@example.org>, c@example.net, not an address"#,
        );
        assert_eq!(
            Value::from(list),
            json!([
                {"name": "Ada Lovelace", "address": "ada@example.com"},
                {"name": "Lee, Bo", "address": "bo@example.org"},
                {"address": "c@example.net"}
            ])
        );
    }

    #[test]
    fn html_reads_as_plain_text_without_its_scripts_or_styles() {
        let html = "<html><head><title>T</title><style>p{color:red}</style></head><body>\
            <h1>Hello&nbsp;there</h1><p>One &amp; two<br>three</p><!-- a > b --><script>alert(1)</script>\
            <ul><li>a</li><li>b</li></ul><p>Caf&eacute; &#8364;5 &#x2014; ok</p></body></html>";
        assert_eq!(html_to_text(html), "Hello there\n\nOne & two\nthree\n\n• a\n• b\n\nCafé €5 — ok");
        assert_eq!(unescape("a &lt;b&gt; &bogus; &"), "a <b> &bogus; &");
    }

    #[test]
    fn a_meeting_invite_is_read_from_its_calendar_part() {
        let ics = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:abc@google.com\r\n\
            DTSTART:20261211T173000Z\r\nDTEND:20261211T180000Z\r\nSUMMARY:Lunch\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let mut msg = gmail_message();
        msg["payload"]["parts"][0]["parts"].as_array_mut().unwrap().push(json!({
            "mimeType": "text/calendar",
            "headers": [{"name": "Content-Type", "value": "text/calendar; charset=\"UTF-8\"; method=REQUEST"}],
            "body": {"data": base64(ics.as_bytes(), true)}
        }));
        let e = Value::from(email_from(&msg).unwrap());
        assert_eq!(e["invite"]["uid"], "abc@google.com");
        assert_eq!(e["invite"]["method"], "REQUEST");
        assert_eq!(e["invite"]["start"], "2026-12-11T17:30:00Z");
        assert_eq!(e["text"], "Lunch on Friday? It's my treat.", "the body is still the plain text");
        assert!(Value::from(email_from(&gmail_message()).unwrap()).get("invite").is_none());
        assert_eq!(calendar_part(&msg), None, "nothing to fetch");

        // As Google Calendar's own invitations come: named, so without its bytes.
        let mut msg = gmail_message();
        let kind = "text/calendar; charset=\"UTF-8\"; method=REQUEST";
        msg["payload"]["parts"][0]["parts"].as_array_mut().unwrap().push(json!({
            "mimeType": "text/calendar", "filename": "invite.ics",
            "headers": [{"name": "Content-Type", "value": kind}],
            "body": {"attachmentId": "A1", "size": ics.len()}
        }));
        assert!(Value::from(email_from(&msg).unwrap()).get("invite").is_none());
        assert_eq!(calendar_part(&msg), Some(("A1".into(), kind.into())));
        assert_eq!(invite_from(ics.as_bytes(), kind).unwrap()["uid"], "abc@google.com");
    }

    fn gmail_message() -> Value {
        let b64 = |s: &str| base64(s.as_bytes(), true);
        json!({
            "id": "m1", "threadId": "t1", "labelIds": ["INBOX", "UNREAD"], "internalDate": "1796029200000",
            "snippet": "Lunch on Friday? It&#39;s my treat",
            "payload": {
                "mimeType": "multipart/mixed",
                "headers": [
                    {"name": "From", "value": "Rosa Mendes <rosa@example.com>"},
                    {"name": "To", "value": "you@example.com"},
                    {"name": "Subject", "value": "Lunch"},
                    {"name": "Message-ID", "value": "<abc@example.com>"}
                ],
                "parts": [
                    {"mimeType": "multipart/alternative", "parts": [
                        {"mimeType": "text/plain", "headers": [{"name": "Content-Type", "value": "text/plain; charset=UTF-8"}], "body": {"data": b64("Lunch on Friday? It's my treat.")}},
                        {"mimeType": "text/html", "body": {"data": b64("<p>Lunch on <b>Friday</b>?</p>")}}
                    ]},
                    {"mimeType": "application/pdf", "filename": "menu.pdf", "body": {"attachmentId": "att1", "size": 5120}}
                ]
            }
        })
    }

    #[test]
    fn a_gmail_message_reads_as_an_email() {
        let e = Value::from(email_from(&gmail_message()).unwrap());
        assert_eq!(e["from"], json!({"name": "Rosa Mendes", "address": "rosa@example.com"}));
        assert_eq!(e["to"], json!([{"address": "you@example.com"}]));
        assert_eq!(
            (e["subject"].as_str(), e["messageId"].as_str()),
            (Some("Lunch"), Some("<abc@example.com>"))
        );
        assert_eq!(e["text"], "Lunch on Friday? It's my treat.");
        assert_eq!(e.get("html"), None, "the HTML part isn't kept");
        assert_eq!(e["snippet"], "Lunch on Friday? It's my treat");
        assert_eq!((e["date"].as_i64(), e["read"].as_bool()), (Some(1_796_029_200_000), Some(false)));
        assert_eq!(
            e["attachments"],
            json!([{"name": "menu.pdf", "type": "application/pdf", "size": 5120, "part": "att1"}])
        );
        assert_eq!(e["labels"], json!(["INBOX", "UNREAD"]));

        // HTML only: the text is read from it; Latin-1 is decoded as such.
        let mut m = gmail_message();
        m["payload"] = json!({
            "mimeType": "text/html",
            "headers": [{"name": "From", "value": "x@example.com"}, {"name": "Content-Type", "value": "text/html; charset=iso-8859-1"}],
            "body": {"data": base64(b"<p>Caf\xe9</p>", true)}
        });
        let e = email_from(&m).unwrap();
        assert_eq!(e["text"], "Café");
        assert_eq!(e.get("html"), None);
        assert_eq!(e.get("attachments"), None);
    }

    #[test]
    fn long_bodies_are_cut_on_a_character_and_marked() {
        let mut m = gmail_message();
        let long = "é".repeat(MAX_BODY_BYTES);
        m["payload"]["parts"][0]["parts"][0]["body"]["data"] = base64(long.as_bytes(), true).into();
        let e = email_from(&m).unwrap();
        let text = e["text"].as_str().unwrap();
        assert!(text.len() <= MAX_BODY_BYTES && text.chars().all(|c| c == 'é'));
        assert_eq!(e["truncated"], true);
    }

    #[test]
    fn a_composed_message_encodes_what_isnt_ascii_and_answers_its_email() {
        let p = Outgoing {
            to: vec![Address { name: Some("Rosa Mendes".into()), address: "rosa@example.com".into() }],
            cc: vec![Address { name: Some("Zoë".into()), address: "zoe@example.org".into() }],
            bcc: vec![],
            subject: String::new(),
            text: "Yes!\nSee you there.".into(),
            attachments: vec![],
        };
        let answering = Answering {
            message_id: "<abc@example.com>".into(),
            references: String::new(),
            subject: "Lunch".into(),
        };
        let raw = String::from_utf8(compose(
            "you@example.com",
            &p,
            Some(&answering),
            &rfc5322_date(1_796_029_200_000),
            "<d1@idealos>",
        ))
        .unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        assert_eq!(
            head.split("\r\n").collect::<Vec<_>>(),
            [
                "From: you@example.com",
                "To: \"Rosa Mendes\" <rosa@example.com>",
                "Cc: =?UTF-8?B?Wm/Dqw==?= <zoe@example.org>",
                "Subject: Re: Lunch",
                "Date: Mon, 30 Nov 2026 09:00:00 +0000",
                "Message-ID: <d1@idealos>",
                "In-Reply-To: <abc@example.com>",
                "References: <abc@example.com>",
                "MIME-Version: 1.0",
                "Content-Type: text/plain; charset=UTF-8",
                "Content-Transfer-Encoding: base64",
            ]
        );
        assert_eq!(unbase64(body.trim()).unwrap(), b"Yes!\r\nSee you there.");
        assert_eq!(reply_subject("RE: Lunch"), "RE: Lunch");

        // A subject with a line break can't smuggle in a header.
        let p = Outgoing { subject: "Hi\r\nBcc: evil@example.com".into(), ..p };
        let raw = String::from_utf8(compose("you@example.com", &p, None, "d", "<x>")).unwrap();
        assert!(raw.contains("Subject: HiBcc: evil@example.com\r\n"), "{raw}");
    }

    #[test]
    fn an_outbox_email_reads_as_a_message_only_if_it_can_be_sent() {
        let m = |v: Value| v.as_object().cloned().unwrap();
        let o = Outgoing::from_email(&m(json!({
            "to": [{"name": " Rosa ", "address": "rosa@example.com"}], "subject": "Hi", "text": "Hello"
        })))
        .unwrap();
        assert_eq!(o.to, [Address { name: Some("Rosa".into()), address: "rosa@example.com".into() }]);
        assert_eq!(Outgoing::from_email(&m(json!({"to": []}))), Err("nobody to send it to".into()));
        for bad in ["a b@example.com", "nobody", "x@", "<x>@y.z", "a@b\nBcc: c@d"] {
            assert!(Outgoing::from_email(&m(json!({"to": [{"address": bad}]}))).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_outbox_emails_files_are_read_with_safe_names_and_types() {
        let m = |v: Value| v.as_object().cloned().unwrap();
        let hash = "ab".repeat(32);
        let o = Outgoing::from_email(&m(json!({
            "to": [{"address": "rosa@example.com"}],
            "attachments": [
                {"name": "../Paris\r\n.jpg", "type": "IMAGE/JPEG", "blob": {"$blob": hash}},
                {"name": " ", "type": "text/html\r\nX-Evil: 1", "blob": {"$blob": hash}},
            ]
        })))
        .unwrap();
        assert_eq!(
            o.attachments.iter().map(|a| (a.name.as_str(), a.mime.as_str())).collect::<Vec<_>>(),
            [("..Paris.jpg", "image/jpeg"), ("attachment", "application/octet-stream")]
        );
        let bad =
            |a: Value| Outgoing::from_email(&m(json!({"to": [{"address": "r@x.org"}], "attachments": a})));
        assert!(bad(json!([{"name": "x", "blob": {"$blob": "nothex"}}])).is_err(), "a blob's hash");
        assert!(bad(json!([{"name": "x", "blob": hash}])).is_err(), "a blob, not a string");
        assert!(bad(json!("x")).is_err());
        let many: Vec<Value> = (0..=MAX_OUT_ATTACHMENTS).map(|_| json!({"blob": {"$blob": hash}})).collect();
        assert!(bad(json!(many)).is_err(), "too many");
    }

    #[test]
    fn a_message_with_files_is_multipart_with_each_file_named() {
        let p = Outgoing {
            to: vec![Address { name: None, address: "rosa@example.com".into() }],
            subject: "Pictures".into(),
            text: "Here.\n".into(),
            attachments: vec![
                OutAttachment {
                    name: "Paris.jpg".into(),
                    mime: "image/jpeg".into(),
                    bytes: vec![0xff, 0xd8, 0, 1],
                    ..Default::default()
                },
                OutAttachment {
                    name: "Zoë \"1\".pdf".into(),
                    mime: "application/pdf".into(),
                    bytes: b"%PDF".repeat(40),
                    ..Default::default()
                },
            ],
            ..Outgoing::default()
        };
        let raw = String::from_utf8(compose("you@example.com", &p, None, "d", "<d1@idealos>")).unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        assert!(head.ends_with("Content-Type: multipart/mixed; boundary=\"=_idealos_d1idealos\""), "{head}");
        let parts: Vec<&str> = body.split("--=_idealos_d1idealos").collect();
        assert_eq!(parts.len(), 5, "before, text, two files, the end: {body}");
        assert_eq!(parts[4], "--\r\n");
        let part = |i: usize| parts[i].trim_start_matches("\r\n").split_once("\r\n\r\n").unwrap();
        assert_eq!(unbase64(&part(1).1.replace("\r\n", "")).unwrap(), b"Here.\r\n");
        let (h, b) = part(2);
        assert!(h.contains("Content-Type: image/jpeg; name=\"Paris.jpg\""), "{h}");
        assert!(h.contains("Content-Disposition: attachment; filename=\"Paris.jpg\""), "{h}");
        assert_eq!(unbase64(&b.replace("\r\n", "")).unwrap(), [0xff, 0xd8, 0, 1]);
        let (h, b) = part(3);
        assert!(h.contains("filename*=UTF-8''Zo%C3%AB%20%221%22.pdf"), "{h}");
        assert!(b.split("\r\n").all(|l| l.len() <= 76), "lines of 76");
        assert_eq!(unbase64(&b.replace("\r\n", "")).unwrap(), b"%PDF".repeat(40));
    }

    #[test]
    fn pictures_with_a_content_id_are_inline_not_attachments() {
        let mut m = gmail_message();
        let parts = m["payload"]["parts"].as_array_mut().unwrap();
        let cid = |id: &str, disposition: &str| json!([{"name": "Content-ID", "value": id}, {"name": "Content-Disposition", "value": disposition}]);
        parts.push(json!({"mimeType": "image/png", "filename": "logo.png", "headers": cid("<logo@x>", "inline"), "body": {"attachmentId": "att2", "size": 900}}));
        parts.push(json!({"mimeType": "image/gif", "filename": "", "headers": cid(" <dot> ", "inline"), "body": {"data": base64(b"GIF89a", true), "size": 6}}));
        // Marked as an attachment, or not a picture: an attachment still.
        parts.push(json!({"mimeType": "image/jpeg", "filename": "photo.jpg", "headers": cid("<p@x>", "attachment; filename=photo.jpg"), "body": {"attachmentId": "att3", "size": 9}}));
        parts.push(json!({"mimeType": "image/svg+xml", "filename": "a.svg", "headers": cid("<svg@x>", "inline"), "body": {"attachmentId": "att4", "size": 9}}));
        let inline = inline_images(&m);
        assert_eq!(
            inline,
            [
                Inline {
                    cid: "logo@x".into(),
                    mime: "image/png".into(),
                    data: None,
                    part: Some("att2".into())
                },
                Inline {
                    cid: "dot".into(),
                    mime: "image/gif".into(),
                    data: Some(b"GIF89a".to_vec()),
                    part: None
                },
            ]
        );
        let e = Value::from(email_from(&m).unwrap());
        let names: Vec<&str> =
            e["attachments"].as_array().unwrap().iter().map(|a| a["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["menu.pdf", "photo.jpg", "a.svg"]);
    }
}
