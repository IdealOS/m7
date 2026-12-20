//! Clipboard history: everything copied, but secrets, kept in db as a `Clip`
//! document (see [`protocol::scene::CLIP_TYPE`]), so the Clipboard app can show
//! it and copy an item again, after a restart too.
//!
//! The clipboard itself stays in memory only: what's on it is gone after a
//! restart, as before. History is a record of it, and it leaves out what must
//! not be kept in plain view: a sensitive item (`sensitive`, which the Passwords
//! app's copies always are) is pasted as usual and never written down. A secret
//! text field's text never reaches the clipboard at all.
//!
//! Each copy sends one `create` to db, then a query for what's past the newest
//! [`CLIP_HISTORY`], which it deletes; dbd erases deleted clips for good a week
//! later. Copying the same thing again, back to back, keeps no second one.

use protocol::scene::{CLIP_HISTORY, CLIP_HISTORY_TEXT, CLIP_TYPE, Clipboard};
use serde_json::{Value, json};

use super::{Desktop, Pending};

/// How many old clips one prune deletes at most; the rest go with later copies.
const PRUNE_BATCH: u32 = 50;

impl Desktop {
    /// Put `clip` on the clipboard, copied in app `app` if that's known, and keep
    /// it in history unless it's sensitive, empty or what was copied last.
    pub(super) fn copy(&mut self, mut clip: Clipboard, app: Option<&str>) {
        if app == Some(protocol::passwords::APP) {
            clip.sensitive = true;
        }
        let again = same_item(&clip, &self.clipboard);
        if !clip.sensitive
            && !again
            && let Some(data) = history_data(&clip, app)
        {
            self.request(None, protocol::db::SERVICE, "create", json!({"type": CLIP_TYPE, "data": data}));
            let past = json!({
                "type": CLIP_TYPE,
                "orderBy": [["$created", "desc"]],
                "offset": CLIP_HISTORY,
                "limit": PRUNE_BATCH,
                "fields": ["app"],
            });
            self.request(Some(Pending::OldClips), protocol::db::SERVICE, "query", past);
        }
        self.clipboard = clip;
    }

    /// The clips past the newest [`CLIP_HISTORY`], found after a copy: delete them.
    pub(super) fn old_clips(&mut self, found: &Value) {
        let docs = found.get("docs").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        let ids: Vec<String> =
            docs.iter().filter_map(|d| d.get("id").and_then(Value::as_str)).map(str::to_owned).collect();
        for id in ids {
            self.request(None, protocol::db::SERVICE, "delete", json!({"id": id}));
        }
    }
}

/// Whether `a` and `b` are the same item, in what would be kept of them.
fn same_item(a: &Clipboard, b: &Clipboard) -> bool {
    a.text == b.text
        && a.html == b.html
        && a.image == b.image
        && a.files == b.files
        && a.sensitive == b.sensitive
}

/// What history keeps of `clip`, copied in app `app`: None for an item with
/// nothing in it. Text and HTML longer than [`CLIP_HISTORY_TEXT`] are cut there,
/// and the clip says so.
pub(super) fn history_data(clip: &Clipboard, app: Option<&str>) -> Option<Value> {
    let html = clip.html.as_deref().filter(|h| !h.is_empty());
    if clip.text.is_empty() && html.is_none() && !clip.has_items() {
        return None;
    }
    let (text, mut truncated) = cut(&clip.text);
    let mut data = json!({"text": text});
    if let Some(h) = html {
        let (h, cut_html) = cut(h);
        truncated |= cut_html;
        data["html"] = json!(h);
    }
    if let Some(i) = &clip.image {
        data["image"] = json!({"$blob": i.blob});
        data["mime"] = json!(i.mime);
        data["width"] = json!(i.width);
        data["height"] = json!(i.height);
    }
    if !clip.files.is_empty() {
        let files: Vec<Value> = clip
            .files
            .iter()
            .map(|f| json!({"name": f.name, "type": f.mime, "size": f.size, "blob": {"$blob": f.blob}}))
            .collect();
        data["files"] = json!(files);
    }
    if let Some(doc) = &clip.doc {
        data["doc"] = json!(doc);
    }
    if let Some(app) = app {
        data["app"] = json!(app);
    }
    if truncated {
        data["truncated"] = json!(true);
    }
    Some(data)
}

/// `s` cut to at most [`CLIP_HISTORY_TEXT`] bytes, at a character, and whether
/// it was.
fn cut(s: &str) -> (&str, bool) {
    if s.len() <= CLIP_HISTORY_TEXT {
        return (s, false);
    }
    (&s[..s.floor_char_boundary(CLIP_HISTORY_TEXT)], true)
}
