//! What a note's body links to and shows, kept in its `links` and `images`.
//!
//! A `TextDocument`'s body names other documents (`[text](doc:<id>)`, with a place
//! in one after a `#`) and blobs (`![alt](blob:<sha-256>)`). Both lists follow it
//! in the same change as each edit, whoever makes it, so backlinks work, the blobs are kept,
//! and undoing the edit undoes both.
//!
//! Edits made apart on two devices each bring lists for their own half of the
//! merged body, so [`Store::sync_import`](crate::Store::sync_import) works the
//! lists out again then. Only then: a record that builds on everything here has
//! its sender's lists, and correcting those could go back and forth for ever
//! between devices that read a body differently.

use loro::{Container, LoroDoc, LoroValue, ValueOrContainer};
use rusqlite::Transaction;
use serde_json::{Map, Value, json};

use crate::{Result, loro_json, refs};

/// The type whose body is read.
const TYPE: &str = "TextDocument";

/// Make the lists of document `id` say what its body does, if it's a note.
/// A list it doesn't have, and doesn't need, isn't added.
pub(crate) fn follow(tx: &Transaction, id: &str, doc_type: &str, doc: &LoroDoc) -> Result<()> {
    if doc_type != TYPE {
        return Ok(());
    }
    let data = loro_json::data(doc);
    let body = match data.get("body") {
        Some(ValueOrContainer::Container(Container::Text(t))) => t.to_string(),
        Some(ValueOrContainer::Value(LoroValue::String(s))) => s.to_string(),
        _ => String::new(),
    };
    let links = find(&body, "](doc:", link).into_iter().filter(|l| *l != id);
    let lists = [
        ("links", links.map(|l| json!({ refs::LINK: l })).collect::<Vec<_>>()),
        ("images", find(&body, "](blob:", image).into_iter().map(|h| json!({ refs::BLOB: h })).collect()),
    ];
    let mut patch = Map::new();
    for (field, list) in lists {
        let there = data.get(field).map(|v| loro_json::to_json(&v));
        if let Some(given) = &there {
            // Whoever gave a list that's wrong should hear of it, though it's replaced.
            refs::check(tx, &json!({ field: given }))?;
        }
        if !list.is_empty() || there.is_some() {
            patch.insert(field.into(), list.into());
        }
    }
    loro_json::merge(&data, &patch, &[], &[])?;
    doc.commit();
    // A picture may be on another device only, or a hash typed by hand.
    refs::expect(tx, &Value::Object(patch))
}

/// What `target` finds after each `start` in `body`, each once, in order.
fn find<'a>(body: &'a str, start: &str, target: fn(&'a str) -> Option<&'a str>) -> Vec<&'a str> {
    let mut seen = std::collections::HashSet::new();
    body.match_indices(start)
        .filter_map(|(at, _)| target(&body[at + start.len()..]))
        .filter(|t| seen.insert(*t))
        .collect()
}

/// The document id `rest` starts with, if a link ends after it, or after a place.
fn link(rest: &str) -> Option<&str> {
    let (id, after) = rest.split_at_checked(36)?;
    if !id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f' | b'-')) {
        return None;
    }
    let after = match after.strip_prefix('#') {
        Some(place) => place.trim_start_matches(|c: char| c != ')' && !c.is_whitespace()),
        None => after,
    };
    after.starts_with(')').then_some(id)
}

/// The hash `rest` starts with, if an image ends after it.
fn image(rest: &str) -> Option<&str> {
    let (hash, after) = rest.split_at_checked(64)?;
    (refs::valid_hash(hash) && after.starts_with(')')).then_some(hash)
}

#[cfg(test)]
mod tests {
    use protocol::db::Doc;

    use super::*;
    use crate::Store;

    const A: &str = "01a21a7a-007e-74b5-9e52-44e947d4b90a";
    const B: &str = "01960000-0000-7000-8000-000000000009";

    fn note(s: &mut Store, body: &str) -> Doc {
        s.create(TYPE, json!({"title": "n", "body": body}).as_object().unwrap(), "t").unwrap()
    }

    fn links(s: &Store, id: &str) -> Vec<String> {
        let doc = s.get(id).unwrap();
        // The table behind backlinks says the same.
        let list: Vec<String> = doc
            .data
            .get("links")
            .and_then(Value::as_array)
            .map_or(vec![], |l| l.iter().map(|l| l["$link"].as_str().unwrap().to_string()).collect());
        let mut table: Vec<String> = s.links(id).unwrap().0.into_iter().map(|l| l.id).collect();
        let mut sorted = list.clone();
        table.sort();
        sorted.sort();
        assert_eq!(table, sorted);
        list
    }

    /// Send everything new in `from` to `to`; how many documents went.
    fn send(from: &mut Store, to: &mut Store) -> usize {
        let out = from.sync_outgoing(100).unwrap();
        for r in &out.records {
            to.sync_import(r, "peer").unwrap();
        }
        from.sync_sent(&out).unwrap();
        out.records.len()
    }

    /// Two devices that sync notes.
    fn pair() -> (Store, Store) {
        let (mut a, mut b) = (Store::open_in_memory().unwrap(), Store::open_in_memory().unwrap());
        a.set_sync_types(&[TYPE]).unwrap();
        b.set_sync_types(&[TYPE]).unwrap();
        (a, b)
    }

    #[test]
    fn a_body_is_read_as_the_editor_did() {
        let h = "a".repeat(64);
        let md = format!(
            "[a](doc:{A}) [b](doc:{A}#page=2&text=x) [é](doc:{B}#page=3) ![x](blob:{h}) ![y](blob:{h}) \
             [c](doc:nope) [d](doc:{A}x) [e](doc:{B}#a b) ![z](blob:{}) [f](doc:",
            "A".repeat(64)
        );
        assert_eq!(find(&md, "](doc:", link), [A, B]);
        assert_eq!(find(&md, "](blob:", image), [h.as_str()]);
        assert!(find(&format!("[e](doc:{B}#a b)"), "](doc:", link).is_empty(), "a space ends it");
        assert!(find("[e](doc:ééééééééééééééééééééééééé", "](doc:", link).is_empty());
    }

    #[test]
    fn the_lists_follow_every_edit_and_its_undo() {
        let mut s = Store::open_in_memory().unwrap();
        let hash = {
            let hash = "c".repeat(64);
            s.add_blob(&hash, 7).unwrap();
            hash
        };
        let n = note(&mut s, "plain");
        assert!(!n.data.contains_key("links") && !n.data.contains_key("images"), "none needed");
        let set = s.splice(&n.id, "body", 5, 0, &format!(" [a](doc:{A}) ![p](blob:{hash})"), "t").unwrap();
        assert_eq!(links(&s, &n.id), [A]);
        assert_eq!(s.get(&n.id).unwrap().data["images"], json!([{ "$blob": hash }]));
        let used = |s: &Store| -> i64 {
            s.conn.query_row("SELECT count(*) FROM blob_refs WHERE hash = ?1", [&hash], |r| r.get(0)).unwrap()
        };
        assert_eq!(used(&s), 1, "the picture is kept");
        // A later edit stays when this one is undone.
        s.splice(&n.id, "body", 0, 0, &format!("[b](doc:{B}) "), "t").unwrap();
        assert_eq!(links(&s, &n.id), [B, A]);
        s.undo(set, "t").unwrap();
        assert_eq!(links(&s, &n.id), [B]);
        assert_eq!(used(&s), 0);
        // Setting the body whole, and a note made with links; none to itself.
        let body = format!("[a](doc:{A}) [me](doc:{})", n.id);
        let d = s.update(&n.id, json!({ "body": body }).as_object().unwrap(), "t").unwrap();
        assert_eq!(d.data["links"], json!([{ "$link": A }]));
        let made = note(&mut s, &format!("[n](doc:{})", n.id));
        assert_eq!(links(&s, &made.id), [n.id.as_str()]);
        assert_eq!(s.links(&n.id).unwrap().1[0].id, made.id, "a backlink");
    }

    #[test]
    fn a_picture_that_is_elsewhere_can_be_named() {
        let mut s = Store::open_in_memory().unwrap();
        let hash = "b".repeat(64);
        let n = note(&mut s, "");
        s.splice(&n.id, "body", 0, 0, &format!("![p](blob:{hash})"), "t").unwrap();
        assert_eq!(s.get(&n.id).unwrap().data["images"], json!([{ "$blob": hash }]));
    }

    #[test]
    fn other_types_keep_the_lists_they_were_given() {
        let mut s = Store::open_in_memory().unwrap();
        let data = json!({"body": format!("[a](doc:{A})"), "links": [{ "$link": B }]});
        let d = s.create("Memo", data.as_object().unwrap(), "t").unwrap();
        assert_eq!(Value::Object(s.get(&d.id).unwrap().data), data);
    }

    #[test]
    fn links_added_apart_are_all_listed_and_syncing_settles() {
        let (mut a, mut b) = pair();
        let n = note(&mut a, "one\ntwo\n");
        send(&mut a, &mut b);
        a.splice(&n.id, "body", 0, 0, &format!("[a](doc:{A})\n"), "t").unwrap();
        b.splice(&n.id, "body", 8, 0, &format!("[b](doc:{B})\n"), "t").unwrap();
        // Both records cross, as they do when each device sends before it reads.
        let (from_a, from_b) = (a.sync_outgoing(9).unwrap(), b.sync_outgoing(9).unwrap());
        a.sync_sent(&from_a).unwrap();
        b.sync_sent(&from_b).unwrap();
        b.sync_import(&from_a.records[0], "a").unwrap();
        a.sync_import(&from_b.records[0], "b").unwrap();
        for s in [&a, &b] {
            assert_eq!(links(s, &n.id), [A, B]);
        }
        let mut rounds = 0;
        while send(&mut a, &mut b) + send(&mut b, &mut a) > 0 {
            rounds += 1;
            assert!(rounds < 4, "the devices keep correcting each other");
        }
        for s in [&a, &b] {
            assert_eq!(links(s, &n.id), [A, B]);
        }
        assert_eq!(a.get(&n.id).unwrap().data, b.get(&n.id).unwrap().data);
    }

    #[test]
    fn a_record_that_builds_on_what_is_here_is_taken_as_it_is() {
        // One from a device that reads bodies differently, or not at all.
        let (mut a, mut b) = pair();
        let n = note(&mut a, "one");
        send(&mut a, &mut b);
        let doc = b.loro(&n.id).unwrap();
        let before = doc.oplog_vv();
        loro_json::splice(&doc, &["body"], 0, 0, &format!("[a](doc:{A})")).unwrap();
        let bytes = doc.export(loro::ExportMode::updates(&before)).unwrap();
        let record = crate::sync::Record {
            id: n.id.clone(),
            doc_type: TYPE.into(),
            created: n.created,
            updated: None,
            bytes,
        };
        assert!(a.sync_import(&record, "old").unwrap());
        assert!(links(&a, &n.id).is_empty());
        assert_eq!(a.sync_outgoing(9).unwrap().records.len(), 0, "nothing to send back");
        // The next edit here puts it right.
        a.splice(&n.id, "body", 0, 0, "x", "t").unwrap();
        assert_eq!(links(&a, &n.id), [A]);
    }
}
