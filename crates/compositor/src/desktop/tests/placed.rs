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
