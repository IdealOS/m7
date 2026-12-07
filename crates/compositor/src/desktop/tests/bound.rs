//! Text fields bound to documents.

use super::*;

#[test]
fn bound_text_fields_load_their_document_and_send_splices() {
    let mut d = desk();
    let out = d.call(request(7, "open_window", json!({"title": "Notes"}), true));
    let window = match &out[..] {
        [Out::Part { data, .. }] => data["window"].as_u64().unwrap(),
        other => panic!("{other:?}"),
    };
    let ops = json!([
        {"op": "create", "id": 2, "type": "text_area", "props": {"bind": {"doc": "d1", "path": "body.text"}, "w": 300, "h": 120}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0}
    ]);
    let out = d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
    let token = out
        .iter()
        .find_map(|o| match o {
            Out::Request { token, method, params, .. } if method == "get" && params["id"] == "d1" => {
                assert_eq!(params["as"], "org.example.test", "read as the app");
                Some(*token)
            }
            _ => None,
        })
        .expect("asks for the document");
    d.call(Call::Reply { token, result: Ok(json!({"id": "d1", "data": {"body": {"text": "héllo"}}})) });
    let area = global(&d, window, 2);
    assert_eq!(prop(&d, area, "_value"), "héllo");
    let at = center(&mut d, area);
    click(&mut d, at);
    key(&mut d, Key::End);
    let out = typed(&mut d, "!");
    let splice = out.iter().find(|o| matches!(o, Out::Request { method, .. } if method == "splice")).unwrap();
    let Out::Request { to, params, .. } = splice else { unreachable!() };
    assert_eq!(
        (to.as_str(), params),
        (
            "db",
            &json!({"id": "d1", "path": "body.text", "at": 5, "delete": 0, "insert": "!", "as": "org.example.test"})
        ),
        "positions in characters, written as the app"
    );
    let out = key(&mut d, Key::Enter);
    assert!(
        out.iter().any(|o| matches!(o, Out::Request { params, .. } if params["insert"] == "\n")),
        "a newline"
    );
}

/// A refused splice doesn't leave the field out of step with its document.
/// Once the edits sent after it are answered (refused too: their offsets
/// came from text db never got), the field reads the document again and
/// shows it, so the next keystroke's splice lands where db expects.
#[test]
fn a_refused_splice_brings_the_field_back_to_its_document() {
    let mut d = desk();
    let requests = |out: &[Out], m: &str| -> Vec<(u64, Value)> {
        out.iter()
            .filter_map(|o| match o {
                Out::Request { token, method, params, .. } if method == m => Some((*token, params.clone())),
                _ => None,
            })
            .collect()
    };
    let busy = || Err(BusError { code: "busy".into(), message: "database is locked".into() });
    let out = d.call(request(7, "open_window", json!({"title": "Notes"}), true));
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let window = data["window"].as_u64().unwrap();
    let ops = json!([
        {"op": "create", "id": 2, "type": "text_area", "props": {"bind": {"doc": "d1", "path": "body"}, "w": 300, "h": 120}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0}
    ]);
    let out = d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
    let get = requests(&out, "get")[0].0;
    let doc =
        |text: &str| json!({"id": "d1", "type": "Note", "created": 1, "updated": 2, "data": {"body": text}});
    d.call(Call::Reply { token: get, result: Ok(doc("hello")) });
    let area = global(&d, window, 2);
    d.call(Call::Doc { node: area, event: json!({"kind": "initial", "as_of": 4, "docs": [doc("hello")]}) });
    let at = center(&mut d, area);
    click(&mut d, at);
    key(&mut d, Key::End);

    // "!" is refused (busy), and "?", sent before that answer, after it.
    let bang = requests(&typed(&mut d, "!"), "splice")[0].0;
    let what = requests(&typed(&mut d, "?"), "splice")[0].clone();
    assert_eq!(what.1["at"], 6);
    let out = d.call(Call::Reply { token: bang, result: busy() });
    assert!(requests(&out, "get").is_empty(), "not read again while \"?\" is in flight");
    // Typing meanwhile sends nothing: its offsets would be wrong too.
    assert!(requests(&typed(&mut d, "x"), "splice").is_empty());
    let past_end =
        BusError { code: "bad_request".into(), message: "characters 6..6 are past the end".into() };
    let out = d.call(Call::Reply { token: what.0, result: Err(past_end) });
    let reread = requests(&out, "get");
    assert_eq!(reread.len(), 1, "read again once nothing is in flight: {out:?}");
    assert_eq!(reread[0].1, json!({"id": "d1", "as": "org.example.test"}));

    // db's text shows, the caret where the lost text was, and the app hears.
    let out = d.call(Call::Reply { token: reread[0].0, result: Ok(doc("hello")) });
    assert_eq!(prop(&d, area, "_value"), "hello");
    assert_eq!(d.edits[&area].caret(), 5);
    assert!(
        out.iter().any(
            |o| matches!(o, Out::Part { data, .. } if data["event"] == "change" && data["value"] == "hello")
        ),
        "the app hears the field's real text: {out:?}"
    );

    // The next keystroke's splice fits the document.
    let next = requests(&typed(&mut d, "!"), "splice");
    assert_eq!(next.len(), 1);
    assert_eq!((next[0].1["at"].clone(), next[0].1["delete"].clone()), (json!(5), json!(0)));
    d.call(Call::Reply { token: next[0].0, result: Ok(json!({"change_set": 5})) });
    d.call(Call::Doc {
        node: area,
        event: json!({"kind": "diff", "as_of": 5, "added": [], "changed": [doc("hello!")], "removed": []}),
    });
    assert_eq!(prop(&d, area, "_value"), "hello!", "and it follows the document as before");
}

/// A bound field follows its document: another writer's change shows, with
/// the caret kept on its character; the field's own echoes, and anything that
/// arrives while its edits are in flight, wait until db has answered them.
#[test]
fn bound_text_fields_follow_their_document() {
    let mut d = desk();
    let out = d.call(request(7, "open_window", json!({"title": "Notes"}), true));
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let window = data["window"].as_u64().unwrap();
    let ops = json!([
        {"op": "create", "id": 2, "type": "text_area", "props": {"bind": {"doc": "d1", "path": "body.text"}, "w": 300, "h": 120}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0}
    ]);
    let out = d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
    let get = out.iter().find_map(|o| match o {
        Out::Request { token, method, .. } if method == "get" => Some(*token),
        _ => None,
    });
    let doc = |text: &str| json!({"id": "d1", "type": "Note", "created": 1, "updated": 2, "data": {"body": {"text": text}}});
    let diff = |text: &str| json!({"kind": "diff", "added": [], "changed": [doc(text)], "removed": []});
    let out = d.call(Call::Reply { token: get.unwrap(), result: Ok(doc("héllo")) });
    let area = global(&d, window, 2);
    assert_eq!(
        out.iter().filter(|o| matches!(o, Out::Follow { .. })).collect::<Vec<_>>(),
        [&Out::Follow {
            node: area,
            params: json!({"type": "Note", "where": {"$id": "d1"}, "as": "org.example.test"})
        }],
        "a live query for the one document, as the app"
    );
    // The first part is what get said: nothing to do.
    let out = d.call(Call::Doc { node: area, event: json!({"kind": "initial", "docs": [doc("héllo")]}) });
    assert!(!out.iter().any(|o| matches!(o, Out::Part { .. })), "{out:?}");

    // Another writer adds text before the caret: it shows, the caret moves along.
    let at = center(&mut d, area);
    click(&mut d, at);
    key(&mut d, Key::End);
    let out = d.call(Call::Doc { node: area, event: diff("well, héllo") });
    assert_eq!(prop(&d, area, "_value"), "well, héllo");
    assert_eq!(d.edits[&area].caret(), 11);
    assert!(
        out.iter().any(|o| matches!(o, Out::Part { data, .. } if data["event"] == "change" && data["value"] == "well, héllo")),
        "the app hears of it: {out:?}"
    );

    // Typing sends a splice. Parts that arrive before db answers it (an
    // older text, then the echo with a third writer's change folded in)
    // leave the shown text alone until the answer comes.
    let out = typed(&mut d, "!");
    let splice = out.iter().find_map(|o| match o {
        Out::Request { token, method, .. } if method == "splice" => Some(*token),
        _ => None,
    });
    d.call(Call::Doc { node: area, event: diff("well, héllo") });
    assert_eq!(prop(&d, area, "_value"), "well, héllo!", "an older text doesn't undo typing");
    d.call(Call::Doc { node: area, event: diff("Oh well, héllo!") });
    assert_eq!(prop(&d, area, "_value"), "well, héllo!", "held while the edit is in flight");
    d.call(Call::Reply { token: splice.unwrap(), result: Ok(json!({})) });
    assert_eq!(prop(&d, area, "_value"), "Oh well, héllo!", "then the newest text shows");
    assert_eq!(d.edits[&area].caret(), 15);
    // The field's own echo is no change at all.
    let out = d.call(Call::Doc { node: area, event: diff("Oh well, héllo!") });
    assert!(!out.iter().any(|o| matches!(o, Out::Part { .. })), "{out:?}");

    // When the field goes, so does its live query.
    let ops = json!([{"op": "destroy", "id": 2}]);
    let out = d.call(request(9, "commit", json!({"window": window, "ops": ops}), false));
    assert!(out.contains(&Out::Detach { node: area }), "{out:?}");
}

/// Fast typing keeps its order. db answers a splice at once and sends the
/// document's new text a moment later, separately, so text made before a
/// splice can arrive after its answer. Shown, it would take the newest
/// characters back, and the next one would land before them.
#[test]
fn text_older_than_a_fields_own_edits_doesnt_undo_them() {
    let mut d = desk();
    let requests = |out: &[Out], m: &str| -> Vec<(u64, Value)> {
        out.iter()
            .filter_map(|o| match o {
                Out::Request { token, method, params, .. } if method == m => Some((*token, params.clone())),
                _ => None,
            })
            .collect()
    };
    let out = d.call(request(7, "open_window", json!({"title": "Notes"}), true));
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let window = data["window"].as_u64().unwrap();
    let ops = json!([
        {"op": "create", "id": 2, "type": "text_area", "props": {"bind": {"doc": "d1", "path": "body"}, "w": 300, "h": 120}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0}
    ]);
    let out = d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
    let get = requests(&out, "get")[0].0;
    let doc =
        |text: &str| json!({"id": "d1", "type": "Note", "created": 1, "updated": 2, "data": {"body": text}});
    let diff = |text: &str, as_of: i64| json!({"kind": "diff", "as_of": as_of, "added": [], "changed": [doc(text)], "removed": []});
    d.call(Call::Reply { token: get, result: Ok(doc("")) });
    let area = global(&d, window, 2);
    d.call(Call::Doc { node: area, event: json!({"kind": "initial", "as_of": 4, "docs": [doc("")]}) });
    let at = center(&mut d, area);
    click(&mut d, at);

    // "a" is answered as change set 5; "b" is sent before its text comes.
    let a = requests(&typed(&mut d, "a"), "splice")[0].0;
    d.call(Call::Reply { token: a, result: Ok(json!({"change_set": 5})) });
    let b = requests(&typed(&mut d, "b"), "splice")[0].0;
    // The part with "a" alone comes while "b" is in flight, and is held...
    d.call(Call::Doc { node: area, event: diff("a", 5) });
    assert_eq!(prop(&d, area, "_value"), "ab");
    // ...and it's older than "b", so "b"'s answer doesn't show it.
    d.call(Call::Reply { token: b, result: Ok(json!({"change_set": 6})) });
    assert_eq!(prop(&d, area, "_value"), "ab", "held text from before b doesn't take b back");
    // Nor does a part from before "b" that comes after its answer.
    d.call(Call::Doc { node: area, event: diff("a", 5) });
    assert_eq!(prop(&d, area, "_value"), "ab", "late text from before b doesn't take b back");

    // So the next character goes after "b".
    let c = requests(&typed(&mut d, "c"), "splice");
    assert_eq!((c[0].1["at"].clone(), c[0].1["insert"].clone()), (json!(2), json!("c")));
    d.call(Call::Reply { token: c[0].0, result: Ok(json!({"change_set": 7})) });

    // Text as new as the field's edits shows, another writer's change and all.
    d.call(Call::Doc { node: area, event: diff("abc", 7) });
    assert_eq!(prop(&d, area, "_value"), "abc");
    d.call(Call::Doc { node: area, event: diff("abc, said Ada", 8) });
    assert_eq!(prop(&d, area, "_value"), "abc, said Ada");
}
