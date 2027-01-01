//! Things placed on a document's pages: behind its words or in front, pinned to a
//! page or a paragraph.

use super::*;

/// The text area, the canvases behind its words and in front, and what's on them:
/// "back" (a rect behind, pinned to page 0) and "front" (a rect pinned to "p1").
const AREA: u64 = 2;
const UNDER: u64 = 3;
const OVER: u64 = 4;
const BACK_PIN: u64 = 5;
const BACK: u64 = 6;
const FRONT_PIN: u64 = 7;
const FRONT: u64 = 8;

struct Page {
    d: Desktop,
    w: u64,
    area: NodeId,
    under: NodeId,
    over: NodeId,
}

/// Three short paragraphs on a 360 by 400 page with 40 px margins, the second named
/// "p1". "back" is 100 by 60 at (40, 40) on the page, behind the first words; "front"
/// is 50 by 30 at (200, 10) from the top of "p1".
fn page() -> Page {
    let mut d = desk();
    let paras = json!([{"runs": [{"text": "First words"}]}, {"name": "p1", "runs": [{"text": "Second"}]},
        {"runs": [{"text": "Third"}]}]);
    let w = open(
        &mut d,
        7,
        json!([
            {"op": "create", "id": AREA, "type": "text_area", "props": {
                "x": 0, "y": 0, "w": 400, "h": 300, "size": 16, "rich": {"rev": 0, "insert": paras},
                "pages": {"w": 360, "h": 400, "margins": [40, 40, 40, 40]}}},
            {"op": "create", "id": UNDER, "type": "canvas", "props": {"edit": true}},
            {"op": "create", "id": OVER, "type": "canvas", "props": {"edit": true}},
            {"op": "create", "id": BACK_PIN, "type": "group", "props": {"anchor": {"page": 0}}},
            {"op": "create", "id": BACK, "type": "rect", "props":
                {"object": "back", "x": 40, "y": 40, "w": 100, "h": 60, "color": "#ff0000"}},
            {"op": "create", "id": FRONT_PIN, "type": "group", "props": {"anchor": {"para": "p1"}}},
            {"op": "create", "id": FRONT, "type": "rect", "props":
                {"object": "front", "x": 200, "y": 10, "w": 50, "h": 30, "color": "#00ff00"}},
            {"op": "insert", "parent": 1, "child": AREA, "index": 0},
            {"op": "insert", "parent": AREA, "child": UNDER, "index": 0},
            {"op": "insert", "parent": AREA, "child": OVER, "index": 1},
            {"op": "insert", "parent": UNDER, "child": BACK_PIN, "index": 0},
            {"op": "insert", "parent": BACK_PIN, "child": BACK, "index": 0},
            {"op": "insert", "parent": OVER, "child": FRONT_PIN, "index": 0},
            {"op": "insert", "parent": FRONT_PIN, "child": FRONT, "index": 0},
        ]),
    );
    d.relayout();
    let node = |d: &Desktop, id| d.apps.scene_node(w, id).unwrap();
    let (area, under, over) = (node(&d, AREA), node(&d, UNDER), node(&d, OVER));
    Page { d, w, area, under, over }
}

impl Page {
    fn node(&self, id: u64) -> NodeId {
        self.d.apps.scene_node(self.w, id).unwrap()
    }

    /// Where `id` is on screen, as it's drawn.
    fn rect(&self, id: u64) -> Rect {
        let at = self.d.scene.placed(self.node(id)).unwrap();
        at.through().bounds(at.rect)
    }

    fn at(&self, id: u64) -> (f32, f32) {
        let r = self.rect(id);
        (r.x, r.y)
    }

    fn middle(&self, id: u64) -> (f32, f32) {
        let r = self.rect(id);
        (r.x + r.w / 2.0, r.y + r.h / 2.0)
    }

    fn set(&mut self, id: u64, props: Value) {
        commit(&mut self.d, 3000, self.w, json!([{"op": "set", "id": id, "props": props}]));
        self.d.relayout();
    }

    fn selected(&self, canvas: NodeId) -> Vec<String> {
        self.d.scene.selected_objects(canvas).into_iter().map(|(n, _)| n).collect()
    }
}

fn near(a: (f32, f32), b: (f32, f32)) {
    assert!((a.0 - b.0).abs() < 0.6 && (a.1 - b.1).abs() < 0.6, "{a:?} isn't {b:?}");
}

fn heard(out: &[Out], event: &str) -> Vec<Value> {
    events(out).into_iter().filter(|(_, e, _)| e == event).map(|(_, _, v)| v).collect()
}

const FREE: Mods = Mods { ctrl: true, logo: true, alt: false, shift: false };

fn pull(d: &mut Desktop, from: (f32, f32), by: (f32, f32)) -> Vec<Out> {
    let mut out = press_at(d, from);
    d.input(Input::Modifiers(FREE));
    out.extend(move_to(d, (from.0 + by.0 / 2.0, from.1 + by.1 / 2.0)));
    out.extend(move_to(d, (from.0 + by.0, from.1 + by.1)));
    out.extend(d.input(Input::Button { pressed: false }).1);
    d.input(Input::Modifiers(Mods::default()));
    out
}

#[test]
fn what_goes_with_a_paragraph_moves_with_it_and_the_rest_stays() {
    let mut p = page();
    let (back, front) = (p.at(BACK), p.at(FRONT));
    // Another line above: "p1" is one lower, and what's pinned to it.
    p.d.set_focus(Some(p.area));
    p.set(AREA, json!({"selection": [0, 0]}));
    key(&mut p.d, Key::Enter);
    p.d.relayout();
    near(p.at(BACK), back);
    let down = p.at(FRONT).1 - front.1;
    assert!((18.0..24.0).contains(&down), "{down}");
}

#[test]
fn a_page_is_measured_from_its_papers_corner() {
    let mut p = page();
    for zoom in [1.0, 0.5] {
        p.set(AREA, json!({"zoom": zoom}));
        // The paper as the text area draws it.
        let doc = p.d.prop(p.area, "_document").unwrap()["papers"][0].clone();
        let n = |i: usize| doc[i].as_f64().unwrap() as f32;
        let area = p.rect(AREA);
        let left = p.d.text_pad(p.area).0;
        let paper = (area.x + left + n(0), area.y + crate::draw::AREA_TOP + n(1));
        near(p.at(BACK), (paper.0 + 40.0 * zoom, paper.1 + 40.0 * zoom));
        assert!((p.rect(BACK).w - 100.0 * zoom).abs() < 0.1);
    }
}

#[test]
fn they_scroll_with_the_page() {
    let mut p = page();
    let (back, front) = (p.at(BACK), p.at(FRONT));
    let mid = p.middle(AREA);
    move_to(&mut p.d, mid);
    p.d.input(Input::Scroll { dx: 0.0, dy: 50.0 });
    p.d.relayout();
    let gone = p.d.prop(p.area, "_scroll").and_then(Value::as_f64).unwrap() as f32;
    assert!(gone > 0.0, "it scrolled");
    near(p.at(BACK), (back.0, back.1 - gone));
    near(p.at(FRONT), (front.0, front.1 - gone));
}

#[test]
fn a_drag_tells_where_it_could_be_pinned_and_pinning_it_there_doesnt_move_it() {
    let mut p = page();
    let front = p.middle(FRONT);
    let out = pull(&mut p.d, front, (-20.0, 60.0));
    let all = heard(&out, "edit");
    let [e] = &all[..] else { panic!("not one edit: {all:?}") };
    let c = &e["changes"][0];
    assert_eq!((c["x"].as_f64(), c["y"].as_f64()), (Some(180.0), Some(70.0)), "{c}");
    assert_eq!((c["on"]["page"].as_u64(), c["on"]["para"].as_u64()), (Some(0), Some(2)), "{c}");
    let before = p.at(FRONT);
    // Pinned to the page, that far down it: how far the page's top is from the pin's.
    let y = 70.0 - c["on"]["page_y"].as_f64().unwrap();
    commit(
        &mut p.d,
        3000,
        p.w,
        json!([
            {"op": "set", "id": FRONT_PIN, "props": {"anchor": {"page": 0}}},
            {"op": "set", "id": FRONT, "props": {"x": 180, "y": y}},
        ]),
    );
    p.d.relayout();
    near(p.at(FRONT), before);
}

#[test]
fn words_over_a_thing_take_the_press_until_its_selected() {
    let mut p = page();
    let back = p.at(BACK);
    // On the first line of words, which it's behind.
    let words = (back.0 + 20.0, back.1 + 8.0);
    click(&mut p.d, words);
    assert_eq!((p.d.focus, p.selected(p.under).len()), (Some(p.area), 0));
    // Lower, past the words' end, where there's only it.
    let clear = (back.0 + 95.0, back.1 + 55.0);
    click(&mut p.d, clear);
    assert_eq!(p.selected(p.under), ["back"]);
    assert_eq!(p.d.focus, Some(p.under));
    // Now it's dragged from anywhere on it.
    let out = pull(&mut p.d, words, (30.0, 0.0));
    assert_eq!(heard(&out, "edit").len(), 1);
}

#[test]
fn one_thing_is_selected_on_a_page_and_escape_goes_back_to_the_words() {
    let mut p = page();
    let (back, front) = (p.at(BACK), p.middle(FRONT));
    click(&mut p.d, (back.0 + 95.0, back.1 + 55.0));
    click(&mut p.d, front);
    assert_eq!((p.selected(p.under).len(), p.selected(p.over)), (0, vec!["front".to_owned()]));
    key(&mut p.d, Key::Escape);
    assert_eq!((p.selected(p.over).len(), p.d.focus), (0, Some(p.area)));
}

#[test]
fn they_are_in_the_pdf_behind_the_words_and_in_front() {
    let mut p = page();
    let sheets = p.d.document_sheets(p.area, &Default::default()).unwrap();
    let [sheet] = &sheets[..] else { panic!("{} pages", sheets.len()) };
    let page = sheet.page.unwrap();
    let ink = |l: &crate::scene::Layer, c: [u8; 4]| {
        l.quads.iter().find(|q| format!("{:?}", q.color).contains(&format!("{c:?}"))).map(|q| q.rect)
    };
    let find = |c| sheet.layers.iter().enumerate().find_map(|(i, l)| Some((i, ink(l, c)?)));
    let (back, red) = find([255, 0, 0, 255]).expect("the one behind");
    let (front, _) = find([0, 255, 0, 255]).expect("the one in front");
    let words = sheet.layers.iter().position(|l| !l.texts.is_empty()).expect("words");
    assert!(back < words && words < front, "{back} {words} {front}");
    assert_eq!((red.x - page.x, red.y - page.y), (40.0, 40.0));
}

/// The page with a text box: "box", 120 by 40 at (100, 60) from the top of "p1", in front
/// of the words, with `rotate` and a text area as large as it.
const BOX_PIN: u64 = 9;
const BOX: u64 = 10;
const WORDS: u64 = 11;

fn boxed(rotate: f32) -> Page {
    let mut p = page();
    let look = json!({"rev": 0, "insert": [{"runs": [{"text": "Boxed words"}]}]});
    commit(
        &mut p.d,
        2999,
        p.w,
        json!([
            {"op": "create", "id": BOX_PIN, "type": "group", "props": {"anchor": {"para": "p1"}}},
            {"op": "create", "id": BOX, "type": "group", "props":
                {"object": "box", "x": 100, "y": 60, "w": 120, "h": 40, "rotate": rotate}},
            {"op": "create", "id": WORDS, "type": "text_area", "props":
                {"x": 0, "y": 0, "w": 120, "h": 40, "size": 16, "fits": true, "rich": look}},
            {"op": "insert", "parent": OVER, "child": BOX_PIN, "index": 1},
            {"op": "insert", "parent": BOX_PIN, "child": BOX, "index": 0},
            {"op": "insert", "parent": BOX, "child": WORDS, "index": 0},
        ]),
    );
    p.d.relayout();
    p
}

fn typed(p: &mut Page, text: &str) -> Vec<Out> {
    text.chars().flat_map(|c| key(&mut p.d, Key::Char(c))).collect()
}

#[test]
fn a_double_click_types_in_a_text_box_and_escape_selects_it_again() {
    let mut p = boxed(0.0);
    let (at, words) = (p.middle(BOX), p.node(WORDS));
    let out = click(&mut p.d, at);
    assert_eq!(p.selected(p.over), ["box"]);
    assert_eq!(p.d.focus, Some(p.over));
    assert!(heard(&out, "typing").is_empty());
    let out = click(&mut p.d, at);
    assert_eq!(p.d.focus, Some(words));
    assert_eq!(heard(&out, "typing"), [json!({"object": "box"})]);
    assert_eq!(p.selected(p.over), ["box"]);
    // A press in it moves the caret, and one on the words of the page leaves it.
    click(&mut p.d, at);
    assert_eq!(p.d.focus, Some(words));
    p.d.edit(words, |e| {
        e.select_range(0, 5);
        None
    });
    let out = key(&mut p.d, Key::Escape);
    assert_eq!(p.d.focus, Some(p.over));
    assert_eq!(heard(&out, "typing"), [json!({"object": null})]);
    assert_eq!(p.selected(p.over), ["box"]);
    // What was selected in them isn't any more.
    let e = &p.d.edits[&words];
    assert_eq!(e.selection(), None);
    // And Enter goes to the end of them.
    key(&mut p.d, Key::Enter);
    assert_eq!(p.d.focus, Some(words));
    let out = typed(&mut p, "!");
    assert_eq!(heard(&out, "edit")[0]["at"], json!(11));
}

#[test]
fn a_box_says_how_tall_its_words_are_and_never_scrolls() {
    let mut p = boxed(0.0);
    let words = p.node(WORDS);
    let tall = |p: &Page| p.d.prop(words, "_tall").and_then(Value::as_f64).unwrap();
    let one = tall(&p);
    let at = p.middle(BOX);
    click(&mut p.d, at);
    click(&mut p.d, at);
    let out = typed(&mut p, " and more of them, over several lines");
    assert!(tall(&p) > 2.0 * one, "{} from {one}", tall(&p));
    assert_eq!(heard(&out, "tall").last(), Some(&json!(tall(&p))));
    assert_eq!(p.d.prop(words, "_scroll").and_then(Value::as_f64), Some(0.0));
}

#[test]
fn the_caret_goes_where_a_turned_box_is_pressed() {
    let mut p = boxed(90.0);
    let words = p.node(WORDS);
    let at = p.middle(BOX);
    click(&mut p.d, at);
    click(&mut p.d, at);
    // Turned a quarter clockwise, its first letters are at the top right.
    let r = p.rect(BOX);
    p.d.object_click = None;
    let out = click(&mut p.d, (r.x + r.w - 14.0, r.y + 13.0));
    assert_eq!(p.d.focus, Some(words), "{out:?}");
    assert!(p.d.edits[&words].caret() <= 1, "{}", p.d.edits[&words].caret());
}

#[test]
fn words_over_a_box_behind_them_take_the_press() {
    let mut p = boxed(0.0);
    // Under the first line of the page's words, on the canvas behind them.
    commit(
        &mut p.d,
        3001,
        p.w,
        json!([
            {"op": "remove", "parent": OVER, "child": BOX_PIN},
            {"op": "insert", "parent": UNDER, "child": BOX_PIN, "index": 1},
            {"op": "set", "id": BOX_PIN, "props": {"anchor": {"page": 0}}},
            {"op": "set", "id": BOX, "props": {"x": 40, "y": 30}},
        ]),
    );
    p.d.relayout();
    let r = p.rect(BOX);
    click(&mut p.d, (r.x + 12.0, r.y + 20.0));
    assert_eq!(p.d.focus, Some(p.area));
}

#[test]
fn a_box_behind_the_words_opens_where_its_bare_and_keeps_the_presses_in_it() {
    let mut p = boxed(0.0);
    commit(
        &mut p.d,
        3001,
        p.w,
        json!([
            {"op": "remove", "parent": OVER, "child": BOX_PIN},
            {"op": "insert", "parent": UNDER, "child": BOX_PIN, "index": 1},
            {"op": "set", "id": BOX_PIN, "props": {"anchor": {"page": 0}}},
            {"op": "set", "id": BOX, "props": {"x": 150, "y": 150}},
        ]),
    );
    p.d.relayout();
    let (at, words) = (p.middle(BOX), p.node(WORDS));
    click(&mut p.d, at);
    assert_eq!(p.selected(p.under), ["box"]);
    click(&mut p.d, at);
    assert_eq!(p.d.focus, Some(words));
    p.d.object_click = None;
    let r = p.rect(BOX);
    click(&mut p.d, (r.x + 12.0, r.y + 12.0));
    assert_eq!(p.d.focus, Some(words));
    assert!(p.d.edits[&words].caret() <= 1, "{}", p.d.edits[&words].caret());
}

#[test]
fn the_wheel_over_a_box_being_typed_in_scrolls_the_page() {
    let mut p = boxed(0.0);
    let at = p.middle(BOX);
    click(&mut p.d, at);
    click(&mut p.d, at);
    let was = p.rect(BOX).y;
    p.d.input(Input::Scroll { dx: 0.0, dy: 30.0 });
    p.d.relayout();
    assert!((p.rect(BOX).y - was).abs() > 5.0, "{} from {was}", p.rect(BOX).y);
    let words = p.node(WORDS);
    assert_eq!(p.d.prop(words, "_scroll").and_then(Value::as_f64).unwrap_or(0.0), 0.0);
}

#[test]
fn a_boxs_words_are_in_the_pdf_without_whats_selected() {
    let mut p = boxed(0.0);
    let at = p.middle(BOX);
    click(&mut p.d, at);
    click(&mut p.d, at);
    p.d.edit(p.node(WORDS), |e| {
        e.select_range(0, 5);
        None
    });
    let sheets = p.d.document_sheets(p.area, &Default::default()).unwrap();
    let texts: Vec<&str> = sheets[0].layers.iter().flat_map(|l| &l.texts).map(|t| t.text.as_str()).collect();
    assert!(texts.contains(&"Boxed words"), "{texts:?}");
    let front = sheets[0].layers.last().unwrap();
    assert!(front.quads.iter().all(|q| q.rect.w > 40.0 || q.rect.h > 40.0), "a selection or a caret");
}

#[test]
fn text_makes_room_for_a_thing_and_dropped_it_stays_where_it_was_let_go() {
    let mut p = page();
    let avoid = |on: Value, y: f64| json!([{"object": "front", "on": on, "y": y, "h": 30}]);
    let set = |p: &mut Page, tx: u64, ops: Value| {
        commit(&mut p.d, tx, p.w, ops);
        p.d.relayout();
    };
    let third = |p: &Page| {
        let flow = p.d.layout.flow(p.area).unwrap();
        flow.anchor(&json!({"page": 0}));
        let at = p.d.prop(p.area, "_document").unwrap()["texts"].as_array().unwrap().last().unwrap()["top"]
            .as_f64();
        at.unwrap()
    };
    let was = third(&p);
    set(
        &mut p,
        3001,
        json!([{"op": "set", "id": AREA, "props": {"avoid": avoid(json!({"para": "p1"}), 10.0)}}]),
    );
    assert!(third(&p) > was + 20.0, "{} from {was}", third(&p));
    // Pulled down below the text, it's by the last paragraph, which closes up under it.
    let from = p.middle(FRONT);
    let out = pull(&mut p.d, from, (0.0, 90.0));
    let let_go = p.rect(FRONT).y;
    let end = heard(&out, "edit").last().unwrap()["changes"][0].clone();
    let on = &end["on"];
    assert_eq!(on["para"], 2);
    let y = end["y"].as_f64().unwrap() - on["para_y"].as_f64().unwrap();
    let paras =
        json!({"rev": 0, "at": 2, "remove": 1, "insert": [{"name": "p2", "runs": [{"text": "Third"}]}]});
    p.d.change_document(p.area, &paras);
    let pin = json!({"para": "p2"});
    set(
        &mut p,
        3002,
        json!([
            {"op": "set", "id": AREA, "props": {"avoid": avoid(pin.clone(), y)}},
            {"op": "set", "id": FRONT_PIN, "props": {"anchor": pin}},
            {"op": "set", "id": FRONT, "props": {"y": y}},
        ]),
    );
    let now = p.rect(FRONT).y;
    assert!((now - let_go).abs() < 0.1, "{now} from {let_go}");
}

#[test]
fn pages_with_no_text_take_no_typing_and_say_which_is_looked_at() {
    let mut p = page();
    let bare = json!({"w": 360, "h": 400, "margins": [40, 40, 40, 40], "least": 3, "bare": true});
    commit(&mut p.d, 3001, p.w, json!([{"op": "set", "id": AREA, "props": {"pages": bare}}]));
    p.d.relayout();
    let r = p.rect(BACK);
    click(&mut p.d, (r.x + 200.0, r.y + 200.0));
    assert_eq!(p.d.focus, Some(p.area));
    assert!(heard(&typed(&mut p, "x"), "edit").is_empty());
    let out = p.d.input(Input::Scroll { dx: 0.0, dy: 450.0 }).1;
    p.d.relayout();
    // 150 down the view, 450 scrolled: 600, less the gaps above two pages and the first.
    assert_eq!(heard(&out, "pages").last(), Some(&json!({"page": 2, "pages": 3, "y": 160})));
}

/// A new box is typed in as soon as it's there, before its page has been worked out.
#[test]
fn typing_in_a_new_box_in_view_doesnt_scroll() {
    let mut p = page();
    let bare = json!({"w": 360, "h": 400, "margins": [40, 40, 40, 40], "least": 3, "bare": true});
    commit(&mut p.d, 3001, p.w, json!([{"op": "set", "id": AREA, "props": {"pages": bare}}]));
    p.d.relayout();
    let r = p.rect(BACK);
    click(&mut p.d, (r.x + 200.0, r.y + 200.0));
    p.d.input(Input::Scroll { dx: 0.0, dy: 450.0 });
    p.d.relayout();
    let scroll = |p: &Page| p.d.prop(p.area, "_scroll").and_then(Value::as_f64);
    let was = scroll(&p);
    assert!(was > Some(400.0), "{was:?}");
    commit(
        &mut p.d,
        3002,
        p.w,
        json!([
            {"op": "create", "id": BOX_PIN, "type": "group", "props": {"anchor": {"page": 1}}},
            {"op": "create", "id": BOX, "type": "group", "props":
                {"object": "box", "x": 100, "y": 120, "w": 120, "h": 40}},
            {"op": "create", "id": WORDS, "type": "text_area", "props":
                {"x": 0, "y": 0, "w": 120, "h": 40, "size": 16, "fits": true, "rich": {"rev": 0, "insert": [{"runs": []}]}}},
            {"op": "insert", "parent": OVER, "child": BOX_PIN, "index": 1},
            {"op": "insert", "parent": BOX_PIN, "child": BOX, "index": 0},
            {"op": "insert", "parent": BOX, "child": WORDS, "index": 0},
            {"op": "set", "id": WORDS, "props": {"focus": true}},
        ]),
    );
    p.d.relayout();
    assert_eq!(p.d.focus, Some(p.node(WORDS)));
    assert_eq!(scroll(&p), was);
}

#[test]
fn a_thing_taken_to_a_narrower_page_doesnt_move_when_its_pinned_there() {
    let mut p = page();
    // The third paragraph's page is 200 wide, in the middle: 80 further right.
    let section = json!({"w": 200, "h": 300, "margins": [40, 40, 40, 40]});
    let third = json!({"section": section, "runs": [{"text": "Third"}]});
    let change = json!({"rich": {"rev": 0, "at": 2, "remove": 1, "insert": [third]}});
    let ops = json!([
        {"op": "set", "id": AREA, "props": change},
        {"op": "set", "id": FRONT_PIN, "props": {"anchor": {"page": 0}}},
        {"op": "set", "id": FRONT, "props": {"x": 150, "y": 530}},
    ]);
    commit(&mut p.d, 3000, p.w, ops);
    p.d.relayout();
    let mid = p.middle(AREA);
    move_to(&mut p.d, mid);
    p.d.input(Input::Scroll { dx: 0.0, dy: 400.0 });
    p.d.relayout();
    let front = p.middle(FRONT);
    let out = pull(&mut p.d, front, (0.0, 30.0));
    let all = heard(&out, "edit");
    let c = &all.last().unwrap()["changes"][0];
    let n = |v: &Value| v.as_f64().unwrap();
    assert_eq!(
        (c["on"]["page"].as_u64(), n(&c["on"]["page_x"]), n(&c["on"]["para_x"])),
        (Some(1), 80.0, 80.0)
    );
    let before = p.at(FRONT);
    let (x, y) = (150.0 - 80.0, 560.0 - n(&c["on"]["page_y"]));
    let ops = json!([
        {"op": "set", "id": FRONT_PIN, "props": {"anchor": {"page": 1}}},
        {"op": "set", "id": FRONT, "props": {"x": x, "y": y}},
    ]);
    commit(&mut p.d, 3001, p.w, ops);
    p.d.relayout();
    near(p.at(FRONT), before);
}
