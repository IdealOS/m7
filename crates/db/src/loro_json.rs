//! JSON in and out of Loro documents.
//!
//! A document's data lives under the root map `data`: objects become Loro maps,
//! arrays Loro lists, and scalars plain values. A string is a plain value, which the
//! last writer sets whole, unless it's one of its type's text fields (see
//! [`crate::schemas::text_fields`]) or has been spliced: then it's collaborative text, and edits made apart merge.
//!
//! An object or array in one of its type's whole fields (see
//! [`crate::schemas::whole_fields`]) is one plain value too: an email's page tree
//! never changes after it arrives, and as a container for every node it made the
//! email's document three times the size. The last writer sets such a field whole,
//! and it stays whole however it is written afterwards.
//!
//! Updates are JSON merge patches (RFC 7396): a key set to `null` is removed, an
//! object merges into the object already there, and anything else replaces the old
//! value. Only what changed is written, so an update logs a small Loro change. An
//! array of plain values (tags, say), or of arrays of those (the moves of a game), that
//! takes the place of another edits the list that's there, so items added and removed
//! apart merge too.

use loro::{
    Container, ExportMode, Frontiers, LoroDoc, LoroList, LoroMap, LoroText, LoroValue, UpdateOptions,
    UpdateTimeoutError, ValueOrContainer,
};
use std::collections::HashMap;

use serde_json::{Map, Number, Value};

use crate::sha256::Sha256;

pub type LoroResult<T> = Result<T, loro::LoroError>;

/// The root map holding a document's data.
pub fn data(doc: &LoroDoc) -> LoroMap {
    doc.get_map("data")
}

/// A JSON scalar as a Loro value. Numbers that fit an `i64` stay integers.
fn scalar(v: &Value) -> LoroValue {
    match v {
        Value::Null => LoroValue::Null,
        Value::Bool(b) => LoroValue::Bool(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => LoroValue::I64(i),
            None => LoroValue::Double(n.as_f64().unwrap_or(0.0)),
        },
        Value::String(s) => LoroValue::String(s.as_str().into()),
        Value::Array(_) | Value::Object(_) => unreachable!("not a scalar"),
    }
}

/// JSON as one plain Loro value, objects and arrays included.
fn plain(v: &Value) -> LoroValue {
    match v {
        Value::Object(o) => {
            LoroValue::Map(o.iter().map(|(k, v)| (k.clone(), plain(v))).collect::<HashMap<_, _>>().into())
        }
        Value::Array(a) => LoroValue::List(a.iter().map(plain).collect::<Vec<_>>().into()),
        v => scalar(v),
    }
}

/// Whether a field holds an object or array as one plain value.
fn is_whole(current: &Option<ValueOrContainer>) -> bool {
    matches!(current, Some(ValueOrContainer::Value(LoroValue::Map(_) | LoroValue::List(_))))
}

/// Whether `v` for the field `key`, which now holds `current`, is to be one plain
/// value: the field is already held whole, or it's one of `whole` and holds no
/// container yet. (A document from before whole fields keeps its containers until
/// [`make_whole`].)
fn goes_whole(key: &str, v: &Value, current: &Option<ValueOrContainer>, whole: &[String]) -> bool {
    let nested = matches!(v, Value::Object(_) | Value::Array(_));
    is_whole(current)
        || (nested
            && whole.iter().any(|w| w == key)
            && !matches!(current, Some(ValueOrContainer::Container(_))))
}

/// `patch` applied to `was` as a merge patch (RFC 7396).
fn patched(was: Option<Value>, patch: &Value) -> Value {
    match (was, patch) {
        (Some(Value::Object(mut was)), Value::Object(patch)) => {
            for (k, v) in patch {
                if v.is_null() {
                    was.remove(k);
                } else {
                    let now = patched(was.remove(k), v);
                    was.insert(k.clone(), now);
                }
            }
            Value::Object(was)
        }
        (_, patch) => strip_nulls(patch),
    }
}

/// Make the fields in `whole` that hold containers hold the same as one plain
/// value. Returns whether any changed. (For moving the documents written before
/// whole fields; nothing calls it yet.)
#[cfg_attr(not(test), expect(dead_code))]
pub fn make_whole(doc: &LoroDoc, whole: &[String]) -> LoroResult<bool> {
    let map = data(doc);
    let mut changed = false;
    for k in whole {
        if let Some(c @ ValueOrContainer::Container(Container::Map(_) | Container::List(_))) = map.get(k) {
            map.insert(k, plain(&to_json(&c)))?;
            changed = true;
        }
    }
    Ok(changed)
}

/// Set `map[key]` to `v`, building containers for objects and arrays.
fn set(map: &LoroMap, key: &str, v: &Value) -> LoroResult<()> {
    match v {
        Value::Object(o) => fill_map(&map.insert_container(key, LoroMap::new())?, o),
        Value::Array(a) => fill_list(&map.insert_container(key, LoroList::new())?, a),
        _ => map.insert(key, scalar(v)),
    }
}

fn fill_map(map: &LoroMap, o: &Map<String, Value>) -> LoroResult<()> {
    for (k, v) in o {
        set(map, k, v)?;
    }
    Ok(())
}

fn fill_list(list: &LoroList, a: &[Value]) -> LoroResult<()> {
    for v in a {
        match v {
            Value::Object(o) => fill_map(&list.push_container(LoroMap::new())?, o)?,
            Value::Array(inner) => fill_list(&list.push_container(LoroList::new())?, inner)?,
            _ => list.push(scalar(v))?,
        }
    }
    Ok(())
}

/// Write a new document's data. The fields in `texts` that are strings are
/// collaborative text from the start, and those in `whole` that are objects or
/// arrays are one plain value each.
pub fn create(
    doc: &LoroDoc,
    data_json: &Map<String, Value>,
    texts: &[String],
    whole: &[String],
) -> LoroResult<()> {
    let map = data(doc);
    for (k, v) in data_json {
        match v {
            Value::String(s) if texts.contains(k) => new_text(&map, k, s)?,
            v if goes_whole(k, v, &None, whole) => map.insert(k, plain(v))?,
            v => set(&map, k, v)?,
        }
    }
    Ok(())
}

/// Make the fields in `texts` that hold a plain string collaborative text holding
/// the same. Devices that each do this to one document, apart, get the same text, so
/// what each writes in it after that merges (see [`shared_from`]).
pub fn make_text(doc: &LoroDoc, texts: &[String]) -> LoroResult<()> {
    let map = data(doc);
    for k in texts {
        if let Some(ValueOrContainer::Value(LoroValue::String(s))) = map.get(k) {
            shared_from(doc, k, &s)?;
        }
    }
    Ok(())
}

/// [`make_text`] for the fields that `patch` gives another string.
pub fn make_patched_text(doc: &LoroDoc, patch: &Map<String, Value>, texts: &[String]) -> LoroResult<()> {
    let now = data(doc);
    let changes = |k: &&String| match (patch.get(*k), now.get(k)) {
        (Some(Value::String(new)), Some(ValueOrContainer::Value(LoroValue::String(old)))) => *new != *old,
        _ => false,
    };
    let changed: Vec<String> = texts.iter().filter(changes).cloned().collect();
    make_text(doc, &changed)
}

/// Put a text holding `s` at `key`, in place of any value there. Where there's
/// none, devices that do this apart get the same text, and what each wrote merges.
fn new_text(map: &LoroMap, key: &str, s: &str) -> LoroResult<()> {
    let text = match map.get(key) {
        None => shared_text(map, key)?,
        Some(_) => map.insert_container(key, LoroText::new())?,
    };
    text.insert(0, s)
}

/// The text every device gets for the missing field `key`, empty.
fn shared_text(map: &LoroMap, key: &str) -> LoroResult<LoroText> {
    let text = map.ensure_mergeable_text(key)?;
    // The field was here before and was removed: Loro brings back what it held.
    text.delete(0, text.len_unicode())?;
    Ok(text)
}

/// Turn the plain string `s` at the top-level field `key` into the text every device
/// gets for it.
///
/// Sharing the text isn't enough: if two devices each typed `s` into it, it would
/// hold `s` twice. So the characters come from a change that is the same, author and
/// all, wherever it's made ([`first_text`]), and Loro takes a change only once.
///
/// If the devices had different strings, not yet synced, the text holds both.
fn shared_from(doc: &LoroDoc, key: &str, s: &str) -> LoroResult<LoroText> {
    let map = data(doc);
    match doc.import(&first_text(key, s)?) {
        Ok(_) => {}
        // The document's history was trimmed (see `reclaim`), and this change belongs
        // before what's left. The text is then this device's own.
        Err(loro::LoroError::ImportUpdatesThatDependsOnOutdatedVersion) => {
            let text = map.insert_container(key, LoroText::new())?;
            text.insert(0, s)?;
            return Ok(text);
        }
        Err(e) => return Err(e),
    }
    map.delete(key)?;
    let text = map.ensure_mergeable_text(key)?;
    // It holds something else if the field was text before.
    retext(&text, s)?;
    Ok(text)
}

/// The change that types `s` into the text for field `key` of an empty document. It
/// must stay the same in every version of Ideal OS.
pub(crate) fn first_text(key: &str, s: &str) -> LoroResult<Vec<u8>> {
    let doc = LoroDoc::new();
    let mut hash = Sha256::default();
    for part in ["idealos-first-text-v1", key, s] {
        hash.update(&(part.len() as u64).to_le_bytes());
        hash.update(part.as_bytes());
    }
    let hash: [u8; 32] = hash.digest();
    let n = u64::from_le_bytes(hash[..8].try_into().expect("8 bytes"));
    // Devices' own ids have the top bit clear. Loro keeps the highest id for itself.
    doc.set_peer_id((n | 1 << 63).min(u64::MAX - 1))?;
    data(&doc).ensure_mergeable_text(key)?.insert(0, s)?;
    doc.commit();
    doc.export(ExportMode::all_updates()).map_err(|e| loro::LoroError::DecodeError(e.to_string().into()))
}

/// `mine` and `theirs`, two edits of the text `base` made apart, merged.
pub fn merge_texts(base: &str, mine: &str, theirs: &str) -> LoroResult<String> {
    let doc = |peer: u64, s: &str| {
        let doc = LoroDoc::new();
        doc.import(&first_text("text", base)?)?;
        doc.set_peer_id(peer)?;
        retext(&data(&doc).ensure_mergeable_text("text")?, s)?;
        doc.commit();
        LoroResult::Ok(doc)
    };
    let (a, b) = (doc(1, theirs)?, doc(2, mine)?);
    let edits = b
        .export(ExportMode::all_updates())
        .map_err(|e| loro::LoroError::DecodeError(e.to_string().into()))?;
    a.import(&edits)?;
    Ok(data(&a).ensure_mergeable_text("text")?.to_string())
}

/// Edit `text` to hold `s`, changing only what differs, so edits made elsewhere to
/// the rest of it stay.
fn retext(text: &LoroText, s: &str) -> LoroResult<()> {
    // Finding the smallest edit between long, very different texts can take
    // seconds; then the stretch that differs is replaced whole.
    let options = UpdateOptions { timeout_ms: Some(50.0), ..UpdateOptions::default() };
    match text.update(s, options) {
        Ok(()) => Ok(()),
        Err(UpdateTimeoutError::Loro(e)) => Err(e),
        Err(UpdateTimeoutError::Timeout) => {
            let (old, new): (Vec<char>, Vec<char>) =
                (text.to_string().chars().collect(), s.chars().collect());
            let start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
            let end =
                old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(a, b)| a == b).count();
            text.delete(start, old.len() - start - end)?;
            text.insert(start, &new[start..new.len() - end].iter().collect::<String>())
        }
    }
}

/// Whether an array holds only plain values, no objects or arrays.
fn is_plain(a: &[Value]) -> bool {
    a.iter().all(|v| !matches!(v, Value::Object(_) | Value::Array(_)))
}

/// Whether an array holds only plain values and arrays of them.
fn is_rows(a: &[Value]) -> bool {
    a.iter().all(|v| match v {
        Value::Array(row) => is_plain(row),
        Value::Object(_) => false,
        _ => true,
    })
}

/// What a list holds, if that's only plain values and lists of them.
fn rows(list: &LoroList) -> Option<Vec<LoroValue>> {
    use LoroValue::{Binary, Container as Id, List, Map};
    let plain = |v: &LoroValue| !matches!(v, Id(_) | List(_) | Map(_) | Binary(_));
    (0..list.len())
        .map(|i| match list.get(i)? {
            ValueOrContainer::Value(v) => plain(&v).then_some(v),
            ValueOrContainer::Container(Container::List(row)) => {
                let row = row.to_vec();
                row.iter().all(plain).then(|| LoroValue::from(row))
            }
            ValueOrContainer::Container(_) => None,
        })
        .collect()
}

/// `v`, a plain value or an array of them, as [`rows`] has it.
fn row(v: &Value) -> LoroValue {
    match v {
        Value::Array(a) => LoroValue::from(a.iter().map(scalar).collect::<Vec<_>>()),
        v => scalar(v),
    }
}

/// Put `v`, a plain value or a list of them, into `list` at `at`.
fn insert_row(list: &LoroList, at: usize, v: &LoroValue) -> LoroResult<()> {
    let LoroValue::List(items) = v else { return list.insert(at, v.clone()) };
    let row = list.insert_container(at, LoroList::new())?;
    items.iter().try_for_each(|v| row.push(v.clone()))
}

/// Past this many pairs to compare, the smallest edit between two lists isn't worth
/// finding.
const MAX_PAIRS: usize = 1_000_000;

/// Edit `list` to hold `want`, with the fewest items put in and taken out, so what
/// another device adds or removes meanwhile stays added or removed. Two that each
/// add the same item leave it there twice. Both hold only plain values and lists of them;
/// `old` is what's in `list` ([`rows`]).
///
/// Written whole each time, a game's 100 moves made its history grow by all of them with
/// each move, and as saving reads the history, a save took 2 to 3 s on the Pi (#1373).
fn relist(list: &LoroList, old: &[LoroValue], want: &[Value]) -> LoroResult<()> {
    let new: Vec<LoroValue> = want.iter().map(row).collect();
    let start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let end = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[start..old.len() - end], &new[start..new.len() - end]);
    let (n, m) = (old.len(), new.len());
    if n.saturating_mul(m) > MAX_PAIRS {
        list.delete(start, n)?;
        return new.iter().enumerate().try_for_each(|(i, v)| insert_row(list, start + i, v));
    }
    // How many items `old[i..]` and `new[j..]` can share, in order.
    let mut shared = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            shared[i][j] = if old[i] == new[j] {
                shared[i + 1][j + 1] + 1
            } else {
                shared[i + 1][j].max(shared[i][j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < n || j < m {
        if i < n && j < m && old[i] == new[j] {
            (i, j) = (i + 1, j + 1);
        } else if j == m || (i < n && shared[i + 1][j] >= shared[i][j + 1]) {
            // Everything before here is as wanted, up to `j`.
            list.delete(start + j, 1)?;
            i += 1;
        } else {
            insert_row(list, start + j, &new[j])?;
            j += 1;
        }
    }
    Ok(())
}

/// Apply a merge patch to `map`, writing only what changes. A string for a field
/// that is text edits the text; one for a field in `texts` makes it text. A field
/// held whole, or new and in `whole`, is written whole.
pub fn merge(
    map: &LoroMap,
    patch: &Map<String, Value>,
    texts: &[String],
    whole: &[String],
) -> LoroResult<()> {
    for (k, v) in patch {
        let current = map.get(k);
        match (v, &current) {
            (Value::Null, None) => {}
            (Value::Null, Some(_)) => map.delete(k)?,
            (v, current) if goes_whole(k, v, current, whole) => {
                let was = current.as_ref().map(to_json);
                let now = patched(was.clone().filter(|_| is_whole(current)), v);
                if was.as_ref() != Some(&now) {
                    map.insert(k, plain(&now))?;
                }
            }
            (Value::Object(o), Some(ValueOrContainer::Container(Container::Map(inner)))) => {
                merge(inner, o, &[], &[])?
            }
            (Value::String(s), Some(ValueOrContainer::Container(Container::Text(text)))) => retext(text, s)?,
            (Value::Array(a), Some(ValueOrContainer::Container(Container::List(list))))
                if is_rows(a)
                    && let Some(old) = rows(list) =>
            {
                relist(list, &old, a)?
            }
            _ => {
                // Replace, unless it's already equal.
                if current.as_ref().map(to_json) != Some(strip_nulls(v)) {
                    match v {
                        Value::String(s) if texts.contains(k) => new_text(map, k, s)?,
                        v => set(map, k, &strip_nulls(v))?,
                    }
                }
            }
        }
    }
    Ok(())
}

/// Make `map` hold exactly `want`, writing only what differs. Text is edited to
/// match; a string for a missing field in `texts` makes it text. A field held
/// whole, or new and in `whole`, is written whole.
pub fn replace(
    map: &LoroMap,
    want: &Map<String, Value>,
    texts: &[String],
    whole: &[String],
) -> LoroResult<()> {
    let gone: Vec<String> = map.keys().map(|k| k.to_string()).filter(|k| !want.contains_key(k)).collect();
    for k in gone {
        map.delete(&k)?;
    }
    for (k, v) in want {
        match (v, map.get(k)) {
            (v, current) if goes_whole(k, v, &current, whole) => {
                if current.as_ref().map(to_json).as_ref() != Some(v) {
                    map.insert(k, plain(v))?;
                }
            }
            (Value::Object(o), Some(ValueOrContainer::Container(Container::Map(inner)))) => {
                replace(&inner, o, &[], &[])?
            }
            (Value::String(s), Some(ValueOrContainer::Container(Container::Text(text)))) => retext(&text, s)?,
            (Value::Array(a), Some(ValueOrContainer::Container(Container::List(list))))
                if is_rows(a)
                    && let Some(old) = rows(&list) =>
            {
                relist(&list, &old, a)?
            }
            (_, current) if current.as_ref().map(to_json).as_ref() == Some(v) => {}
            (Value::String(s), _) if texts.contains(k) => new_text(map, k, s)?,
            _ => set(map, k, v)?,
        }
    }
    Ok(())
}

/// A merge patch's nulls inside a new object mean "absent", so a replaced object
/// is stored without them (RFC 7396 applies the patch to an empty object).
fn strip_nulls(v: &Value) -> Value {
    match v {
        Value::Object(o) => Value::Object(
            o.iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| (k.clone(), strip_nulls(v))).collect(),
        ),
        other => other.clone(),
    }
}

/// The JSON for one value or container.
pub fn to_json(v: &ValueOrContainer) -> Value {
    value_json(&v.get_deep_value())
}

fn value_json(v: &LoroValue) -> Value {
    match v {
        LoroValue::Null => Value::Null,
        LoroValue::Bool(b) => Value::Bool(*b),
        LoroValue::I64(i) => Value::Number((*i).into()),
        LoroValue::Double(d) => Number::from_f64(*d).map(Value::Number).unwrap_or(Value::Null),
        LoroValue::String(s) => Value::String(s.to_string()),
        LoroValue::List(items) => Value::Array(items.iter().map(value_json).collect()),
        LoroValue::Map(m) => Value::Object(m.iter().map(|(k, v)| (k.to_string(), value_json(v))).collect()),
        // Not produced by this module; shown as null rather than failing a read.
        LoroValue::Binary(_) | LoroValue::Container(_) => Value::Null,
    }
}

/// Edit the text at `path` (map keys) of the document's data: at character `at`,
/// delete `delete`, insert `insert`. The field becomes a Loro text (a plain string
/// there is converted first); missing maps along the way are created. Returns the
/// version the edit starts from, which is after any conversion: undoing back to it
/// leaves the field a text, so edits to that text can be redone. Fails with a
/// description of what's wrong if the path or range doesn't fit the document.
pub fn splice(
    doc: &LoroDoc,
    path: &[&str],
    at: usize,
    delete: usize,
    insert: &str,
) -> Result<Frontiers, String> {
    let fail = |e: loro::LoroError| e.to_string();
    let (last, parents) = path.split_last().ok_or("an empty path")?;
    let mut start = doc.oplog_frontiers();
    let mut map = data(doc);
    for key in parents {
        map = match map.get(key) {
            Some(ValueOrContainer::Container(Container::Map(m))) => m,
            None => map.insert_container(key, LoroMap::new()).map_err(fail)?,
            Some(_) => return Err(format!("{key} isn't an object")),
        };
    }
    let text = match map.get(last) {
        Some(ValueOrContainer::Container(Container::Text(t))) => t,
        Some(ValueOrContainer::Value(LoroValue::String(s))) => {
            let t = if parents.is_empty() {
                shared_from(doc, last, &s).map_err(fail)?
            } else {
                let t = map.insert_container(last, LoroText::new()).map_err(fail)?;
                t.insert(0, s.as_ref()).map_err(fail)?;
                t
            };
            doc.commit();
            start = doc.oplog_frontiers();
            t
        }
        None => shared_text(&map, last).map_err(fail)?,
        Some(ValueOrContainer::Value(LoroValue::Null)) => {
            map.insert_container(last, LoroText::new()).map_err(fail)?
        }
        Some(_) => return Err(format!("{last} isn't text")),
    };
    let len = text.len_unicode();
    // Written so a huge `delete` can't overflow past the check.
    if at > len || delete > len - at {
        return Err(format!(
            "characters {at}..{} are past the end of {last} ({len} long)",
            at.saturating_add(delete)
        ));
    }
    if delete > 0 {
        text.delete(at, delete).map_err(fail)?;
    }
    if !insert.is_empty() {
        text.insert(at, insert).map_err(fail)?;
    }
    doc.commit();
    Ok(start)
}

/// A document's data as a JSON object.
pub fn read(doc: &LoroDoc) -> Map<String, Value> {
    match value_json(&data(doc).get_deep_value()) {
        Value::Object(o) => o,
        _ => Map::new(),
    }
}

/// Every string in `v`, for the full-text index.
pub fn strings<'a>(v: &'a Value, out: &mut Vec<&'a str>) {
    match v {
        Value::String(s) => out.push(s),
        Value::Array(a) => a.iter().for_each(|v| strings(v, out)),
        // Link targets and blob hashes are ids, not words anyone searches for.
        Value::Object(o) if crate::refs::is_ref(o) => {}
        Value::Object(o) => o.values().for_each(|v| strings(v, out)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use loro::ContainerTrait;
    use serde_json::json;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn doc_with(v: Value) -> LoroDoc {
        let doc = LoroDoc::new();
        create(&doc, &obj(v), &[], &[]).unwrap();
        doc.commit();
        doc
    }

    #[test]
    fn json_round_trips_through_loro() {
        let v = json!({"s": "hi", "n": 3, "f": 2.5, "b": true, "z": null, "big": 18446744073709551615u64,
            "list": [1, {"a": [true]}, [2, 3]], "obj": {"x": {"y": "deep"}}});
        let back = Value::Object(read(&doc_with(v.clone())));
        let mut expected = v;
        expected["big"] = json!(18446744073709551615u64 as f64); // beyond i64: stored as a double
        assert_eq!(back, expected);
    }

    #[test]
    fn merge_patches_follow_rfc_7396() {
        let doc = doc_with(json!({"a": 1, "keep": "x", "obj": {"p": 1, "q": 2}, "list": [1, 2]}));
        merge(
            &data(&doc),
            &obj(json!({"a": null, "obj": {"q": null, "r": 3}, "list": [9], "new": {"m": null, "n": 1}})),
            &[],
            &[],
        )
        .unwrap();
        doc.commit();
        assert_eq!(
            Value::Object(read(&doc)),
            json!({"keep": "x", "obj": {"p": 1, "r": 3}, "list": [9], "new": {"n": 1}})
        );
    }

    #[test]
    fn a_plain_list_is_edited_where_it_differs() {
        let list = |doc: &LoroDoc| match data(doc).get("list") {
            Some(ValueOrContainer::Container(Container::List(l))) => l,
            other => panic!("not a list: {other:?}"),
        };
        let (long, longer): (Vec<u32>, Vec<u32>) = ((0..1500).collect(), (1000..2500).collect());
        for (from, to) in [
            (json!(["a", "b", "c"]), json!(["a", "x", "c", "d"])),
            (json!([]), json!(["a"])),
            (json!(["a", "b"]), json!([])),
            (json!(["b", "a", "b"]), json!(["a", "b", "a"])),
            (json!([1, null, true]), json!([1.0, null, "1", true])),
            (json!(long), json!(longer)),
        ] {
            for whole in [false, true] {
                let doc = doc_with(json!({ "list": from }));
                let there = list(&doc).id();
                let want = obj(json!({ "list": to }));
                let edit = if whole { replace } else { merge };
                edit(&data(&doc), &want, &[], &[]).unwrap();
                doc.commit();
                assert_eq!(read(&doc), want);
                assert_eq!(list(&doc).id(), there, "the same list, edited");
            }
        }
        // One that holds objects, before or after, is replaced.
        for (from, to) in [(json!([{"a": 1}]), json!(["a"])), (json!(["a"]), json!(["a", {"a": 1}]))] {
            let doc = doc_with(json!({ "list": from }));
            let there = list(&doc).id();
            merge(&data(&doc), &obj(json!({ "list": to })), &[], &[]).unwrap();
            assert_eq!(read(&doc)["list"], to);
            assert_ne!(list(&doc).id(), there);
        }
    }

    #[test]
    fn unchanged_values_write_nothing() {
        let doc = doc_with(json!({"a": 1, "obj": {"p": [1, 2]}, "s": "same"}));
        let before = doc.oplog_vv();
        merge(&data(&doc), &obj(json!({"a": 1, "obj": {"p": [1, 2]}, "s": "same", "gone": null})), &[], &[])
            .unwrap();
        doc.commit();
        assert_eq!(doc.oplog_vv(), before, "no ops for a patch that changes nothing");
    }

    #[test]
    fn strings_are_collected_from_everywhere() {
        let v = json!({"a": "one", "b": ["two", {"c": "three"}], "d": 4});
        let mut out = Vec::new();
        strings(&v, &mut out);
        out.sort();
        assert_eq!(out, ["one", "three", "two"]);
    }

    fn tree() -> Value {
        json!({"tag": "div", "kids": [{"tag": "p", "kids": ["hi"]}, {"tag": "img", "attrs": {"w": 3}}]})
    }

    fn held(doc: &LoroDoc, key: &str) -> Option<ValueOrContainer> {
        data(doc).get(key)
    }

    #[test]
    fn a_whole_field_is_one_plain_value_and_reads_the_same() {
        let whole = ["page".to_owned()];
        let v = json!({"page": tree(), "other": tree(), "page2": "text"});
        let (a, b) = (LoroDoc::new(), LoroDoc::new());
        create(&a, &obj(v.clone()), &[], &whole).unwrap();
        create(&b, &obj(v.clone()), &[], &[]).unwrap();
        a.commit();
        b.commit();
        assert_eq!(Value::Object(read(&a)), v);
        assert_eq!(read(&a), read(&b), "the same JSON either way");
        assert!(is_whole(&held(&a, "page")));
        assert!(matches!(held(&a, "other"), Some(ValueOrContainer::Container(_))), "only the fields named");
        assert!(matches!(held(&b, "page"), Some(ValueOrContainer::Container(_))));
        let (small, big) =
            (a.export(ExportMode::Snapshot).unwrap().len(), b.export(ExportMode::Snapshot).unwrap().len());
        assert!(small < big, "{small} bytes whole, {big} as containers");
    }

    #[test]
    fn a_whole_field_stays_whole_however_it_is_written() {
        let whole = ["page".to_owned()];
        let doc = LoroDoc::new();
        create(&doc, &obj(json!({"page": tree(), "n": 1})), &[], &whole).unwrap();
        doc.commit();
        let before = doc.oplog_vv();

        // The same again writes nothing, patched or replaced.
        merge(&data(&doc), &obj(json!({"page": tree()})), &[], &whole).unwrap();
        replace(&data(&doc), &obj(json!({"page": tree(), "n": 1})), &[], &whole).unwrap();
        doc.commit();
        assert_eq!(doc.oplog_vv(), before, "nothing written");

        // A patch merges into it as into any object, nulls removing keys, and one
        // from code that doesn't know the type's whole fields keeps it whole.
        merge(
            &data(&doc),
            &obj(json!({"page": {"tag": "span", "kids": null, "new": {"a": null, "b": 2}}})),
            &[],
            &[],
        )
        .unwrap();
        doc.commit();
        assert_eq!(read(&doc)["page"], json!({"tag": "span", "new": {"b": 2}}));
        assert!(is_whole(&held(&doc, "page")));

        replace(&data(&doc), &obj(json!({"page": [1, {"x": [2]}], "n": 1})), &[], &[]).unwrap();
        doc.commit();
        assert_eq!(read(&doc)["page"], json!([1, {"x": [2]}]));
        assert!(is_whole(&held(&doc, "page")));

        // A new field named whole is whole from a patch too; removed, it's gone.
        let whole = ["page".to_owned(), "late".to_owned()];
        merge(&data(&doc), &obj(json!({"late": {"a": {"b": null, "c": 1}}, "page": null})), &[], &whole)
            .unwrap();
        doc.commit();
        assert_eq!(Value::Object(read(&doc)), json!({"late": {"a": {"c": 1}}, "n": 1}));
        assert!(is_whole(&held(&doc, "late")));
    }

    #[test]
    fn a_document_from_before_keeps_its_containers_until_made_whole() {
        let whole = ["page".to_owned()];
        let doc = doc_with(json!({"page": tree(), "n": 1}));
        merge(&data(&doc), &obj(json!({"page": {"tag": "span"}})), &[], &whole).unwrap();
        replace(&data(&doc), &obj(json!({"page": {"tag": "b", "kids": []}, "n": 1})), &[], &whole).unwrap();
        doc.commit();
        assert!(matches!(held(&doc, "page"), Some(ValueOrContainer::Container(_))));

        let was = read(&doc);
        assert!(make_whole(&doc, &whole).unwrap());
        doc.commit();
        assert_eq!(read(&doc), was, "the same JSON");
        assert!(is_whole(&held(&doc, "page")));
        assert!(!make_whole(&doc, &whole).unwrap(), "already whole");
    }

    #[test]
    fn devices_that_set_a_whole_field_apart_agree_on_one_of_them() {
        let whole = ["page".to_owned()];
        let a = LoroDoc::new();
        a.set_peer_id(1).unwrap();
        create(&a, &obj(json!({"page": {"v": 0}})), &[], &whole).unwrap();
        a.commit();
        let b = LoroDoc::new();
        b.set_peer_id(2).unwrap();
        b.import(&a.export(ExportMode::Snapshot).unwrap()).unwrap();
        merge(&data(&a), &obj(json!({"page": {"v": 1, "a": true}})), &[], &whole).unwrap();
        merge(&data(&b), &obj(json!({"page": {"v": 2, "b": true}})), &[], &whole).unwrap();
        a.commit();
        b.commit();
        a.import(&b.export(ExportMode::all_updates()).unwrap()).unwrap();
        b.import(&a.export(ExportMode::all_updates()).unwrap()).unwrap();
        assert_eq!(read(&a), read(&b));
        let page = &read(&a)["page"];
        assert!(
            *page == json!({"v": 1, "a": true}) || *page == json!({"v": 2, "b": true}),
            "one writer's, whole: {page}"
        );
    }
}
