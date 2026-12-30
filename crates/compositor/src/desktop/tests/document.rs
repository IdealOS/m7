//! Text areas that hold a document (`rich`), as its app and the user edit it.

use super::*;

const AREA: u64 = 2;

fn doc(d: &mut Desktop, paras: Value) -> (u64, NodeId) {
    let w = open(
        d,
        7,
        json!([
            {"op": "create", "id": AREA, "type": "text_area", "props": {
                "x": 0, "y": 0, "w": 400, "h": 300, "size": 16, "rich": {"rev": 0, "insert": paras},
                "pages": {"w": 360, "h": 400, "margins": [40, 40, 40, 40]}}},
            {"op": "insert", "parent": 1, "child": AREA, "index": 0},
            {"op": "listen", "id": AREA, "events": ["select", "copy", "paste"]},
            {"op": "set", "id": AREA, "props": {"focus": true}},
        ]),
    );
    d.relayout();
    let node = d.apps.scene_node(w, AREA).unwrap();
    (w, node)
}

fn edits(out: &[Out]) -> Vec<Value> {
    events(out).into_iter().filter(|e| e.1 == "edit").map(|e| e.2).collect()
}

fn set(d: &mut Desktop, w: u64, props: Value) {
    commit(d, 3000, w, json!([{"op": "set", "id": AREA, "props": props}]));
}

#[test]
fn typing_tells_the_app_what_changed_and_how_it_looks() {
    let mut d = desk();
    let (w, node) = doc(&mut d, json!([{"runs": [{"text": "Hi", "weight": "bold"}]}]));
    let out = key(&mut d, Key::Char('A'));
    let e = json!({"at": 0, "remove": 0, "insert": "A", "rev": 1, "seen": 1, "look": {"weight": "bold"}});
    assert_eq!(edits(&out), [e]);
    assert_eq!(d.text_value(node), "AHi");
    // A look for the next letter, which the ones after it take from it.
    set(&mut d, w, json!({"typing": {"italic": true}}));
    let out = typed(&mut d, "bc");
    let said: Vec<_> = edits(&out).into_iter().map(|e| e["look"].clone()).collect();
    assert_eq!(said, [json!({"italic": true}), json!({"italic": true})]);
    // The app's change, from before "c": it stays.
    set(
        &mut d,
        w,
        json!({"rich": {"rev": 2, "at": 0, "remove": 1, "insert": [{"runs": [{"text": "Ab"}, {"text": "Hi"}]}]}}),
    );
    assert_eq!(d.text_value(node), "AbcHi");
    d.relayout();
    let shown = d.prop(node, "_document").unwrap();
    assert_eq!(shown["texts"][0]["text"], "AbcHi");
}

#[test]
fn a_lists_keys_go_to_the_app() {
    let mut d = desk();
    let (w, _) = doc(&mut d, json!([{"marker": "1.", "indent": 24, "runs": [{"text": "a"}]}]));
    let asked = |out: &[Out]| {
        events(out).into_iter().filter(|e| e.1 == "paragraph").map(|e| e.2["key"].clone()).collect::<Vec<_>>()
    };
    assert_eq!(asked(&key(&mut d, Key::Backspace)), ["backspace"]);
    assert_eq!(asked(&key(&mut d, Key::Tab)), ["indent"]);
    set(&mut d, w, json!({"selection": [1, 1]}));
    assert_eq!(edits(&key(&mut d, Key::Enter)).len(), 1, "a new item");
    assert_eq!(asked(&key(&mut d, Key::Enter)), ["enter"], "an empty one ends the list");
}

#[test]
fn a_picture_is_selected_before_its_deleted_and_text_goes_beside_it() {
    let mut d = desk();
    let blob = "a".repeat(64);
    let picture = json!({"picture": {"blob": blob, "w": 50, "h": 40}});
    let (w, node) = doc(&mut d, json!([picture, {"runs": [{"text": "x"}]}]));
    set(&mut d, w, json!({"selection": [2, 2]}));
    assert!(edits(&key(&mut d, Key::Backspace)).is_empty());
    assert_eq!(d.edits[&node].selection(), Some((0, 1)));
    set(&mut d, w, json!({"selection": [1, 1]}));
    key(&mut d, Key::Char('y'));
    assert_eq!(d.text_value(node), "\u{fffc}\ny\nx");
    set(&mut d, w, json!({"selection": [0, 0]}));
    typed(&mut d, "zz");
    assert_eq!(d.text_value(node), "zz\n\u{fffc}\ny\nx");
}

#[test]
fn it_exports_a_page_for_each_page() {
    let mut d = desk();
    let many: Vec<Value> = (0..40).map(|i| json!({"runs": [{"text": format!("Line {i}")}]})).collect();
    let (w, _) = doc(&mut d, json!(many));
    let p = json!({"window": w, "canvases": [AREA], "format": "pdf", "title": "Doc"});
    let out = d.call(request(90, "export_canvas", p, false));
    let job = out.into_iter().find_map(|o| if let Out::Export { job, .. } = o { Some(job) } else { None });
    let made = job.expect("no pictures to wait for").run().unwrap();
    let pdf = ::pdf::Document::open(made.bytes).unwrap();
    assert_eq!(pdf.page_count(), 3);
}
