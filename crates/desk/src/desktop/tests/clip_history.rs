//! Clipboard history: each copy is kept as a `Clip` in db, but secrets.

use super::*;
use protocol::scene::{CLIP_HISTORY, CLIP_HISTORY_TEXT, CLIP_TYPE, ClipImage};

const CMD: Mods = Mods { ctrl: false, alt: false, shift: false, logo: true };

/// The db requests in `out`: method and params.
fn to_db(out: &[Out]) -> Vec<(String, Value)> {
    out.iter()
        .filter_map(|o| match o {
            Out::Request { to, method, params, .. } if to == "db" => Some((method.clone(), params.clone())),
            _ => None,
        })
        .collect()
}

/// The clips `out` makes: each one's data.
fn clips(out: &[Out]) -> Vec<Value> {
    to_db(out)
        .into_iter()
        .filter(|(m, p)| m == "create" && p["type"] == CLIP_TYPE)
        .map(|(_, p)| p["data"].clone())
        .collect()
}

/// `set_clipboard` from app `app`.
fn set(d: &mut Desktop, app: &str, item: Value) -> Vec<Out> {
    let from = Some(Sender::App { app: app.into(), conn: 9 });
    let out =
        d.call(Call::Request { id: 77, from, method: "set_clipboard".into(), params: item, stream: false });
    assert!(out.iter().any(|o| matches!(o, Out::Respond { id: 77, result: Ok(_) })), "{out:?}");
    out
}

#[test]
fn copying_in_a_text_field_keeps_a_clip_with_the_app_it_came_from() {
    let mut d = desk();
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": 4, "type": "text_field", "props": {"w": 200}},
            {"op": "insert", "parent": 1, "child": 4, "index": 0},
        ]),
    );
    let field = global(&d, w, 4);
    d.set_focus(Some(field));
    typed(&mut d, "hello");
    d.input(Input::Key { key: Key::Char('a'), mods: CMD });
    let out = d.input(Input::Key { key: Key::Char('c'), mods: CMD }).1;
    assert_eq!(clips(&out), [json!({"text": "hello", "app": "org.example.test"})]);
    // Then it looks for clips past the most kept, to delete them.
    let (method, past) = to_db(&out).pop().unwrap();
    assert_eq!((method.as_str(), &past["offset"]), ("query", &json!(CLIP_HISTORY)));
    // Copying it again, back to back, keeps no second one.
    let out = d.input(Input::Key { key: Key::Char('c'), mods: CMD }).1;
    assert!(clips(&out).is_empty());
    assert_eq!(d.clipboard.text, "hello");
}

#[test]
fn what_the_passwords_app_copies_is_pasted_but_never_kept() {
    let mut d = desk();
    let out = set(&mut d, protocol::passwords::APP, json!({"text": "hunter2"}));
    assert!(to_db(&out).is_empty(), "nothing goes to db: {out:?}");
    assert_eq!(d.clipboard.text, "hunter2");
    assert!(d.clipboard.sensitive, "taken as a secret");
    // Any app may say an item is a secret.
    let out = set(&mut d, "org.example.test", json!({"text": "s3cret", "sensitive": true}));
    assert!(to_db(&out).is_empty());
    assert_eq!(d.clipboard.text, "s3cret");
    // Clearing the clipboard (as Passwords does after a minute) keeps nothing either.
    assert!(to_db(&set(&mut d, "org.example.test", json!({"text": ""}))).is_empty());
    // Other apps' copies are kept.
    let out = set(&mut d, "org.example.test", json!({"text": "plain"}));
    assert_eq!(clips(&out), [json!({"text": "plain", "app": "org.example.test"})]);
}

#[test]
fn a_clip_keeps_a_picture_by_its_blob_and_cuts_long_text() {
    let mut d = desk();
    let blob = "ab".repeat(32);
    let image = ClipImage { blob: blob.clone(), mime: "image/png".into(), width: 4, height: 3 };
    let item = protocol::Clipboard { text: "A cat".into(), image: Some(image), ..Default::default() };
    let out = set(&mut d, "org.example.photos", serde_json::to_value(&item).unwrap());
    assert_eq!(
        clips(&out),
        [json!({"text": "A cat", "image": {"$blob": blob}, "mime": "image/png", "width": 4, "height": 3,
                "app": "org.example.photos"})]
    );
    // Text past what history keeps is cut, at a character, and the clip says so.
    let long = "é".repeat(CLIP_HISTORY_TEXT);
    let out = set(&mut d, "org.example.test", json!({"text": long, "html": "<b>x</b>"}));
    let [clip] = &clips(&out)[..] else { panic!("{out:?}") };
    let kept = clip["text"].as_str().unwrap();
    assert!(kept.len() <= CLIP_HISTORY_TEXT && kept.len() > CLIP_HISTORY_TEXT - 2);
    assert_eq!((&clip["html"], &clip["truncated"]), (&json!("<b>x</b>"), &json!(true)));
    assert_eq!(d.clipboard.text.len(), long.len(), "the clipboard itself has all of it");
}

#[test]
fn clips_past_the_most_kept_are_deleted() {
    let mut d = desk();
    let out = set(&mut d, "org.example.test", json!({"text": "new"}));
    let token = out
        .iter()
        .find_map(|o| match o {
            Out::Request { to, method, token, .. } if to == "db" && method == "query" => Some(*token),
            _ => None,
        })
        .expect("a query for old clips");
    let found = json!({"docs": [{"id": "c1", "type": CLIP_TYPE}, {"id": "c2", "type": CLIP_TYPE}]});
    let out = d.call(Call::Reply { token, result: Ok(found) });
    assert_eq!(
        to_db(&out),
        [("delete".to_owned(), json!({"id": "c1"})), ("delete".to_owned(), json!({"id": "c2"}))]
    );
}

#[test]
fn a_clip_keeps_files_by_their_blobs_and_bad_files_are_refused() {
    let mut d = desk();
    let blob = "cd".repeat(32);
    let file = json!({"name": "plan.pdf", "mime": "application/pdf", "size": 13, "blob": blob});
    let out = set(&mut d, "org.moxon-os.files", json!({"text": "plan.pdf", "files": [file]}));
    assert_eq!(
        clips(&out),
        [json!({"text": "plan.pdf", "files": [{"name": "plan.pdf", "type": "application/pdf", "size": 13,
                "blob": {"$blob": blob}}], "app": "org.moxon-os.files"})]
    );
    assert_eq!(d.clipboard.files.len(), 1);
    for bad in [
        json!({"name": "../x", "mime": "text/plain", "size": 1, "blob": blob}),
        json!({"name": "x", "mime": "text/plain\r\nX: y", "size": 1, "blob": blob}),
        json!({"name": "x", "mime": "text/plain", "size": 1, "blob": "nothex"}),
    ] {
        let item =
            protocol::Clipboard { files: vec![serde_json::from_value(bad).unwrap()], ..Default::default() };
        assert!(item.check().is_err(), "{item:?}");
    }
}
