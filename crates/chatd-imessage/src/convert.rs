//! What the Mac says, as the fields of `Conversation` and `Message` documents
//! (`docs/chat-service.md`). A field that's null isn't there.

use base64::prelude::{BASE64_STANDARD, Engine};
use computer_link::messages::{Conversation, Kind, MAX_ID, MAX_PHOTO, Message, Person, cut};
use protocol::chat::SNIPPET_CHARS;
use serde_json::{Map, Value, json};

/// `ChatAccount.service` for this service.
pub const KIND: &str = "imessage";
/// `sender.id` of the user's own messages. No address looks like it.
pub const ME: &str = "me";

/// What stands in for a message that's left out as a one-time code.
pub const CODE: &str = "A sign-in code, which stays on your Mac";
/// What stands in for one that nothing here can show.
pub const OTHER: &str = "Something that only Messages on your Mac can show";
/// Why one of the user's own has an error.
pub const FAILED: &str = "Your Mac couldn't send this.";
/// Why nothing can be sent from here.
pub const READ_ONLY: &str = "Replies are off. Turn them on in the Companion app on your Mac.";
/// Why something else than a new text can't.
pub const TEXT_ONLY: &str = "Only text can be sent through your Mac, not an answer to one message.";
pub const TOO_LONG: &str = "This is too long to send through your Mac.";
/// What's said when the Mac hasn't. A message may be on its way then.
pub const NO_ANSWER: &str = "Your Mac hasn't said that this was sent. Look in Messages there, or try again.";

/// The furthest a message's time may be past this device's: clocks differ.
const AHEAD_MS: i64 = 24 * 60 * 60 * 1000;

fn object(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => unreachable!("written as an object"),
    }
}

/// What to call `p`.
pub fn name_of(p: &Person) -> &str {
    p.name.as_deref().map(str::trim).filter(|n| !n.is_empty()).unwrap_or(&p.address)
}

/// What a conversation is called: its name, or else who's in it.
fn title(c: &Conversation) -> String {
    let mut title = match c.name.as_deref().map(str::trim) {
        Some(n) if !n.is_empty() => n.to_owned(),
        _ => c.people.iter().map(name_of).collect::<Vec<_>>().join(", "),
    };
    cut(&mut title, MAX_ID);
    if title.is_empty() { "Conversation".into() } else { title }
}

/// What can be done in a conversation, by whether its Mac `sends`.
pub fn sending(sends: bool) -> Map<String, Value> {
    let only = |yes: bool| if yes { Value::Bool(true) } else { Value::Null };
    object(json!({"readOnly": only(!sends), "textOnly": only(sends)}))
}

/// `c`'s fields, but for the account's and what's worked out from its messages.
pub fn conversation(c: &Conversation, sends: bool) -> Map<String, Value> {
    let members: Vec<Value> = c
        .people
        .iter()
        .filter(|p| !p.address.is_empty())
        .map(|p| json!({"id": p.address, "name": name_of(p)}))
        .collect();
    let mut network = if c.service.is_empty() { KIND.into() } else { c.service.to_lowercase() };
    cut(&mut network, 32);
    let mut fields = object(json!({
        "service": KIND,
        "remoteId": c.id,
        "name": title(c),
        "kind": if c.group { "group" } else { "direct" },
        "network": network,
        "memberCount": members.len() + 1,
        "members": members,
    }));
    fields.extend(sending(sends));
    fields
}

/// Give the members in `want` the photos they have in `known`: those come on their own.
pub fn keep_photos(want: &mut Map<String, Value>, known: Option<&Value>) {
    let known = known.and_then(Value::as_array);
    for m in want.get_mut("members").and_then(Value::as_array_mut).into_iter().flatten() {
        let same = known.into_iter().flatten().find(|k| k["id"] == m["id"]);
        if let Some(photo) = same.and_then(|k| k.get("photo")) {
            m["photo"] = photo.clone();
        }
    }
}

/// The bytes of a [`Change::Photo`](computer_link::messages::Change)'s picture, if it's a JPEG.
pub fn photo(jpeg: &str) -> Option<Vec<u8>> {
    let bytes = BASE64_STANDARD.decode(jpeg).ok()?;
    (bytes.len() <= MAX_PHOTO && bytes.starts_with(&[0xff, 0xd8, 0xff])).then_some(bytes)
}

/// `m`'s fields, but for its links: who sent it as `members` (of its conversation's
/// document) calls them, and the time at most a day past `now`.
pub fn message(m: &Message, members: &Value, now: i64) -> Map<String, Value> {
    let sender = if m.mine {
        json!({"id": ME, "name": "You", "me": true})
    } else {
        let from = m.from.as_deref().unwrap_or("");
        let known = members.as_array().into_iter().flatten().find(|p| p["id"] == from);
        let name = known.and_then(|p| p["name"].as_str()).unwrap_or(from);
        json!({"id": from, "name": if name.is_empty() { "Someone" } else { name }})
    };
    let (kind, text) = match m.kind {
        Kind::Text => ("text", m.text.as_str()),
        Kind::Event => ("system", m.text.as_str()),
        Kind::Unsent => ("text", ""),
        Kind::Code => ("notice", CODE),
        Kind::Other => ("notice", OTHER),
    };
    let unsent = m.kind == Kind::Unsent;
    let reactions: Vec<Value> = m
        .reactions
        .iter()
        .filter(|r| !unsent && !r.emoji.is_empty() && r.count > 0)
        .map(|r| json!({"emoji": r.emoji, "count": r.count, "mine": r.mine}))
        .collect();
    let files: Vec<Value> = m
        .files
        .iter()
        .filter(|_| !unsent)
        .map(|f| {
            let name = if f.name.is_empty() { "File" } else { &f.name };
            let mut file = json!({"name": name, "size": f.size.min(i64::MAX as u64)});
            if let Some(mime) = f.mime.as_ref().filter(|m| m.len() <= 128) {
                file["type"] = json!(mime);
            }
            file
        })
        .collect();
    let some = |list: Vec<Value>| if list.is_empty() { Value::Null } else { list.into() };
    let sent = m.sent.clamp(0, now.saturating_add(AHEAD_MS));
    object(json!({
        "remoteId": m.id,
        "kind": kind,
        "sender": sender,
        "text": text,
        "truncated": m.cut.then_some(true),
        "sent": sent,
        "reactions": some(reactions),
        "attachments": some(files),
        // The Mac says that it was edited, not when.
        "edited": (m.edited && !unsent).then_some(sent),
        "redacted": unsent.then_some(true),
        "syncError": m.failed.then_some(FAILED),
    }))
}

/// `Conversation.lastMessage`, for `m`, a message's fields.
pub fn last(m: &Map<String, Value>) -> Value {
    let text = m.get("text").and_then(Value::as_str).unwrap_or("");
    let file = || m.get("attachments").and_then(|a| a[0]["name"].as_str()).unwrap_or("");
    let text = match m.get("redacted") {
        Some(Value::Bool(true)) => "Message deleted".into(),
        _ if text.trim().is_empty() => snippet(file()),
        _ => snippet(text),
    };
    json!({"text": text, "sender": m.get("sender").map(|s| s["name"].clone()), "sent": m.get("sent")})
}

/// The start of `text`, on one line.
fn snippet(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= SNIPPET_CHARS {
        return line;
    }
    let start: String = line.chars().take(SNIPPET_CHARS - 1).collect();
    format!("{}…", start.trim_end())
}

/// The fields of `want` that aren't so in `data`: none if there's nothing to write.
pub fn changes(data: &Map<String, Value>, want: Map<String, Value>) -> Map<String, Value> {
    want.into_iter().filter(|(k, v)| data.get(k).unwrap_or(&Value::Null) != v).collect()
}
