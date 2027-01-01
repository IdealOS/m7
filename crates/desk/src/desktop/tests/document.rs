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
    let plain = made.bytes.clone();
    let pdf = ::pdf::Document::open(made.bytes).unwrap();
    assert_eq!(pdf.page_count(), 3);

    // What's misspelled isn't marked on paper.
    set(&mut d, w, json!({"marks": [[0, 4], [7, 11]]}));
    d.relayout();
    let p = json!({"window": w, "canvases": [AREA], "format": "pdf", "title": "Doc"});
    let out = d.call(request(91, "export_canvas", p, false));
    let job = out.into_iter().find_map(|o| if let Out::Export { job, .. } = o { Some(job) } else { None });
    assert!(job.unwrap().run().unwrap().bytes == plain);
}

#[test]
fn a_section_is_exported_at_its_own_size() {
    let mut d = desk();
    let wide = json!({"w": 600, "h": 300, "margins": [40, 40, 40, 40]});
    let (w, _) =
        doc(&mut d, json!([{"runs": [{"text": "One"}]}, {"section": wide, "runs": [{"text": "Two"}]}]));
    let p = json!({"window": w, "canvases": [AREA], "format": "pdf", "title": "Doc"});
    let out = d.call(request(90, "export_canvas", p, false));
    let job = out.into_iter().find_map(|o| if let Out::Export { job, .. } = o { Some(job) } else { None });
    let made = job.expect("no pictures to wait for").run().unwrap();
    let pdf = ::pdf::Document::open(made.bytes).unwrap();
    // In points, 72 to the inch.
    let sizes: Vec<_> = (0..pdf.page_count()).map(|i| pdf.page_size(i).unwrap()).collect();
    assert_eq!(sizes, [(270.0, 300.0), (450.0, 225.0)]);
}

#[test]
fn backspace_at_the_start_of_a_section_goes_to_the_app() {
    let mut d = desk();
    let section = json!({"w": 600, "h": 300});
    let paras = json!([{"runs": [{"text": "a"}]}, {"section": section, "runs": [{"text": "b"}]}]);
    let (w, _) = doc(&mut d, paras);
    set(&mut d, w, json!({"selection": [2, 2]}));
    let out = key(&mut d, Key::Backspace);
    assert!(edits(&out).is_empty());
    assert!(events(&out).iter().any(|e| e.1 == "paragraph" && e.2["key"] == "backspace"));
}

#[test]
fn a_tall_picture_down_the_document_stays_in_view_with_the_caret_by_it() {
    let mut d = desk();
    let picture = json!({"break": true, "picture": {"blob": "a".repeat(64), "w": 200, "h": 250}});
    let (w, node) = doc(&mut d, json!([{"runs": [{"text": "a"}]}, picture]));
    set(&mut d, w, json!({"selection": [2, 2]}));
    d.relayout();
    let scroll = d.prop(node, "_scroll").and_then(Value::as_f64).unwrap();
    assert!(scroll > 300.0, "it's on the second page: {scroll}");
}

/// Where the middle of character `at` of the document is.
fn on_letter(d: &mut Desktop, node: NodeId, at: usize) -> (f32, f32) {
    let rect = d.scene.screen_rects()[&node].0;
    let font = d.font_of(node);
    let (l, r) = d.text_pad(node);
    let text = d.text_value(node);
    let b = d.layout.selection_rects(node, &text, &font, Some(rect.w - l - r), at, at + 1)[0];
    (rect.x + l + b.x + b.w / 2.0, rect.y + crate::draw::AREA_TOP + b.y + b.h / 2.0)
}

#[test]
fn a_secondary_click_on_a_mark_offers_what_the_app_says() {
    let mut d = desk();
    let (w, node) =
        doc(&mut d, json!([{"runs": [{"text": "I beleive you"}]}, {"runs": [{"text": "a tset"}]}]));
    set(&mut d, w, json!({"marks": [[2, 9], [16, 20]], "mark_menu": true}));
    d.relayout();
    assert_eq!(d.prop(node, "_marks").unwrap().as_array().unwrap().len(), 2);
    let labels = |d: &Desktop| d.menu.as_ref().map(|m| m.labels.clone()).unwrap_or_default();

    // Off a mark, the text's own menu.
    let at = on_letter(&mut d, node, 11);
    assert!(events(&right_click(&mut d, at)).iter().all(|e| e.1 != "mark"));
    assert_eq!(labels(&d)[0], "Cut");
    key(&mut d, Key::Escape);

    // On one, its word is selected, and the app is asked.
    let at = on_letter(&mut d, node, 8);
    let out = right_click(&mut d, at);
    assert!(events(&out).iter().any(|e| e.1 == "mark" && e.2 == json!([2, 9])), "{:?}", events(&out));
    assert_eq!(d.edits[&node].selection(), Some((2, 9)));
    assert_eq!(labels(&d)[..2], ["One moment\u{2026}", "Cut"]);
    // An answer about another word isn't for this menu. The right one goes on top.
    set(&mut d, w, json!({"mark_menu": {"at": [16, 20], "items": ["test"]}}));
    assert_eq!(labels(&d)[0], "One moment\u{2026}");
    set(&mut d, w, json!({"mark_menu": {"at": [2, 9], "items": ["believe", "Ignore Spelling"]}}));
    assert_eq!(labels(&d)[..3], ["believe", "Ignore Spelling", "Cut"]);
    key(&mut d, Key::Down);
    let out = key(&mut d, Key::Enter);
    let chosen = json!({"at": [2, 9], "item": "Ignore Spelling"});
    assert!(events(&out).iter().any(|e| e.1 == "mark_menu" && e.2 == chosen), "{:?}", events(&out));

    // With nothing to offer, only the text's own menu is left.
    right_click(&mut d, at);
    set(&mut d, w, json!({"mark_menu": {"at": [2, 9], "items": []}}));
    assert_eq!(labels(&d)[0], "Cut");
}

#[test]
fn marks_move_along_with_typing() {
    let mut d = desk();
    let (w, node) =
        doc(&mut d, json!([{"runs": [{"text": "I beleive you"}]}, {"runs": [{"text": "a tset"}]}]));
    set(&mut d, w, json!({"marks": [[2, 9], [16, 20]], "selection": [0, 0]}));
    typed(&mut d, "So ");
    assert_eq!(d.prop(node, "marks"), Some(&json!([[5, 12], [19, 23]])));
    // One that's typed in is no longer that word.
    set(&mut d, w, json!({"selection": [7, 7]}));
    key(&mut d, Key::Backspace);
    assert_eq!(d.prop(node, "marks"), Some(&json!([[18, 22]])));
}

#[test]
fn a_link_opens_with_command_held_and_is_in_the_pdf() {
    let mut d = desk();
    let link =
        |to: &str| json!({"runs": [{"text": "See "}, {"text": "the site", "link": to}, {"text": " now"}]});
    let (w, node) = doc(&mut d, json!([link("https://moxon.example/a b"), link("javascript:alert(1)")]));
    let at = on_letter(&mut d, node, 8);
    let links =
        |out: &[Out]| events(out).into_iter().filter(|e| e.1 == "link").map(|e| e.2).collect::<Vec<_>>();
    // A plain click only puts the caret there.
    assert_eq!(links(&click(&mut d, at)), [] as [Value; 0]);
    let caret = d.edits[&node].caret();
    assert!((7..=9).contains(&caret), "{caret}");
    let held = Mods { logo: true, ..Mods::default() };
    d.input(Input::Modifiers(held));
    assert_eq!(links(&click(&mut d, at)), [json!("https://moxon.example/a b")]);
    let off = on_letter(&mut d, node, 1);
    assert_eq!(links(&click(&mut d, off)), [] as [Value; 0]);
    d.input(Input::Modifiers(Mods::default()));

    // The PDF has the web address, and not the script.
    let p = json!({"window": w, "canvases": [AREA], "format": "pdf", "title": "Doc"});
    let out = d.call(request(90, "export_canvas", p, false));
    let job = out.into_iter().find_map(|o| if let Out::Export { job, .. } = o { Some(job) } else { None });
    let bytes = job.unwrap().run().unwrap().bytes;
    let has = |what: &str| bytes.windows(what.len()).any(|b| b == what.as_bytes());
    assert!(has("(https://moxon.example/a%20b)"), "the link is there");
    assert!(!has("javascript"), "only safe ones are");
}

#[test]
fn selecting_over_cells_takes_whole_rows_and_delete_empties_them() {
    let mut d = desk();
    let cell = |row: &str, col: &str, text: &str| json!({"runs": [{"text": text}], "cell": {"table": "t", "row": row, "column": col}});
    let (w, node) = doc(
        &mut d,
        json!([
            {"runs": [{"text": "before"}]},
            cell("1", "a", "one"), cell("1", "b", "two"),
            cell("2", "a", "three"), cell("2", "b", "four"),
            {"runs": [{"text": "after"}]},
        ]),
    );
    set(&mut d, w, json!({"tables": {"t": {"columns": [{"id": "a"}, {"id": "b"}]}}}));
    let text = |d: &Desktop| d.edits[&node].text().to_owned();
    let (one, two) = (on_letter(&mut d, node, 8), on_letter(&mut d, node, 12));
    assert!(two.0 > one.0 + 50.0 && (two.1 - one.1).abs() < 1.0, "side by side: {one:?} {two:?}");

    // Backspace at a cell's start does nothing.
    click(&mut d, one);
    key(&mut d, Key::Home);
    assert_eq!(edits(&key(&mut d, Key::Backspace)), [] as [Value; 0]);
    assert_eq!(text(&d), "before\none\ntwo\nthree\nfour\nafter");

    // Tab is the app's, wherever in the cell.
    key(&mut d, Key::End);
    let out = key(&mut d, Key::Tab);
    assert!(events(&out).iter().any(|e| e.1 == "paragraph" && e.2 == json!({"key": "indent", "at": 10})));

    // Dragged from one cell to the next, all of the row is selected.
    d.input(Input::MotionTo { x: one.0, y: one.1 });
    d.input(Input::Button { pressed: true });
    d.input(Input::MotionTo { x: two.0, y: two.1 });
    assert_eq!(d.edits[&node].selection(), Some((7, 14)));
    // Back in the cell it's from, only what's dragged over.
    d.input(Input::MotionTo { x: one.0 + 1.0, y: one.1 });
    assert!(d.edits[&node].selection().is_none_or(|(a, b)| a >= 7 && b <= 10));
    d.input(Input::MotionTo { x: two.0, y: two.1 });
    d.input(Input::Button { pressed: false });

    // Each cell's text goes by itself, and the app hears they're one edit.
    let said = edits(&key(&mut d, Key::Backspace));
    let each: Vec<_> =
        said.iter().map(|s| (s["at"].clone(), s["remove"].clone(), s["more"].clone())).collect();
    assert_eq!(each, [(json!(11), json!(3), json!(true)), (json!(7), json!(3), Value::Null)]);
    assert_eq!(text(&d), "before\n\n\nthree\nfour\nafter");
    assert_eq!(d.edits[&node].caret(), 7);
    key(&mut d, Key::Char('x'));
    assert_eq!(text(&d), "before\nx\n\nthree\nfour\nafter");
}

#[test]
fn a_line_between_a_tables_columns_drags() {
    let mut d = desk();
    let cell = |col: &str, text: &str| json!({"runs": [{"text": text}], "cell": {"table": "t", "row": "1", "column": col}});
    let (w, node) = doc(&mut d, json!([cell("a", "one"), cell("b", "two"), {"runs": [{"text": "after"}]}]));
    let tables =
        |a: f32, b: f32| json!({"tables": {"t": {"columns": [{"id": "a", "w": a}, {"id": "b", "w": b}]}}});
    set(&mut d, w, tables(1.0, 1.0));
    let (left, two) = (on_letter(&mut d, node, 0), on_letter(&mut d, node, 4));
    // The line is just left of the second cell's words.
    let line = (0..30).map(|i| (two.0 - i as f32, two.1)).find(|&(x, y)| {
        d.input(Input::MotionTo { x, y });
        d.cursor_shape() == Shape::ResizeEw
    });
    let line = line.expect("there's a line to take");
    let told = |out: &[Out]| events(out).into_iter().find(|e| e.1 == "table").map(|e| e.2);
    let drag = |d: &mut Desktop, by: f32| {
        d.input(Input::MotionTo { x: line.0, y: line.1 });
        d.input(Input::Button { pressed: true });
        d.input(Input::MotionTo { x: line.0 + by, y: line.1 });
    };

    // Escape puts it back, and nothing is told.
    drag(&mut d, 60.0);
    let moved = on_letter(&mut d, node, 4);
    assert!((moved.0 - two.0 - 60.0).abs() < 1.0, "it shows as it's dragged");
    key(&mut d, Key::Escape);
    assert_eq!(on_letter(&mut d, node, 4), two);
    assert_eq!(told(&d.input(Input::Button { pressed: false }).1), None);

    drag(&mut d, 60.0);
    let e = told(&d.input(Input::Button { pressed: false }).1).expect("the app hears");
    assert_eq!(e["table"], "t");
    let (a, b) =
        (e["columns"][0]["w"].as_f64().unwrap() as f32, e["columns"][1]["w"].as_f64().unwrap() as f32);
    assert!((a - b - 120.0).abs() < 0.5, "{a} {b}");
    assert_eq!(on_letter(&mut d, node, 4), moved, "it stays till the app says");
    set(&mut d, w, tables(a, b));
    assert!((on_letter(&mut d, node, 4).0 - moved.0).abs() < 1.0);
    // Undone by the app, it's as it was.
    set(&mut d, w, tables(1.0, 1.0));
    assert_eq!(on_letter(&mut d, node, 4), two);
    assert_eq!(on_letter(&mut d, node, 0), left);
}
