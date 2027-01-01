//! The Apps menu as a pie menu (the `desktop.pie_menu` setting).

use super::*;

/// Where the tests open it.
const AT: (f32, f32) = (640.0, 420.0);

fn pie_desk() -> Desktop {
    let mut d = desk();
    d.call(Call::PieMenu { on: true });
    d
}

/// `loose` apps in no category, Cards (Games), and Settings and Activity Monitor
/// (System), as db answers.
fn apps(loose: usize) -> Value {
    let app = |id: String, name: String, category: Option<&str>| {
        let mut data = json!({"id": id, "name": name});
        if let Some(c) = category {
            data["category"] = json!(c);
        }
        json!({"id": id, "type": "App", "created": 1, "updated": 1, "data": data})
    };
    let mut docs: Vec<Value> =
        (0..loose).map(|i| app(format!("org.example.a{i:02}"), format!("App {i:02}"), None)).collect();
    docs.push(app("org.moxon-os.cards".into(), "Cards".into(), Some("Games")));
    docs.push(app("org.moxon-os.settings".into(), "Settings".into(), Some("System")));
    docs.push(app("org.moxon-os.monitor".into(), "Activity Monitor".into(), Some("System")));
    json!({ "docs": docs })
}

fn answer_with(d: &mut Desktop, out: &[Out], docs: Value) {
    let [Out::Request { token, .. }] = out else { panic!("{out:?}") };
    d.call(Call::Reply { token: *token, result: Ok(docs) });
}

/// The pie opened by a secondary click at `at`.
fn open_pie(d: &mut Desktop, at: (f32, f32), loose: usize) {
    let out = right_click(d, at);
    answer_with(d, &out, apps(loose));
}

fn launched(out: &[Out]) -> Vec<String> {
    out.iter()
        .filter_map(|o| match o {
            Out::Request { to, method, params, .. } if to == "session" && method == "launch" => {
                params["app"].as_str().map(str::to_owned)
            }
            _ => None,
        })
        .collect()
}

/// The middle of the text `text` of overlay `root`, on the screen.
pub(super) fn label(d: &mut Desktop, root: NodeId, text: &str) -> (f32, f32) {
    d.relayout();
    let ids = (root + 10..root + 1_000).take_while(|&id| d.scene.node(id).is_some());
    let id = ids
        .into_iter()
        .find(|&id| d.prop(id, "text").and_then(Value::as_str) == Some(text))
        .unwrap_or_else(|| panic!("no {text}"));
    let r = d.scene.screen_rects()[&id].0;
    (r.x + r.w / 2.0, r.y + r.h / 2.0)
}

fn labels(d: &Desktop) -> Vec<String> {
    d.menu.as_ref().expect("open").labels.clone()
}

fn sub_labels(d: &Desktop) -> Option<Vec<String>> {
    d.menu.as_ref()?.sub.as_ref().map(|s| s.labels.clone())
}

#[test]
fn the_setting_switches_between_the_list_and_the_pie() {
    let mut d = desk();
    open_pie(&mut d, AT, 2);
    assert!(d.menu.as_ref().expect("open").pie.is_none(), "a list without it");
    key(&mut d, Key::Escape);
    d.call(Call::PieMenu { on: true });
    open_pie(&mut d, AT, 2);
    assert!(d.menu.as_ref().expect("open").pie.is_some());
    assert_eq!(
        labels(&d),
        ["Games", "System", "App 00", "App 01", "Screenshot", "Sleep", "Shut Down"],
        "what the list has"
    );
    let r = d.menu.as_ref().unwrap().rect;
    assert_eq!((r.x + r.w / 2.0, r.y + r.h / 2.0), AT, "about the pointer");
    key(&mut d, Key::Escape);
    assert!(d.menu.is_none() && d.scene.node(MENU).is_none());
    d.call(Call::PieMenu { on: false });
    open_pie(&mut d, AT, 2);
    assert!(d.menu.as_ref().expect("open").pie.is_none());
}

#[test]
fn many_apps_in_no_category_share_a_slice() {
    let mut d = pie_desk();
    open_pie(&mut d, AT, 15);
    assert_eq!(labels(&d), ["Apps", "Games", "System", "Screenshot", "Sleep", "Shut Down"]);
    let at = label(&mut d, MENU, "Apps");
    move_to(&mut d, at);
    assert_eq!(sub_labels(&d).expect("its items").len(), 15);
    let at = label(&mut d, SUBMENU, "App 07");
    assert_eq!(launched(&click(&mut d, at)), ["org.example.a07"]);
    assert!(d.menu.is_none() && d.scene.node(MENU).is_none() && d.scene.node(SUBMENU).is_none());
}

#[test]
fn a_slice_with_items_opens_them_outside_it_and_a_click_chooses() {
    let mut d = pie_desk();
    open_pie(&mut d, AT, 2);
    let system = label(&mut d, MENU, "System");
    // A click on the slice keeps its items open.
    assert!(launched(&click(&mut d, system)).is_empty());
    assert_eq!(sub_labels(&d), Some(vec!["Activity Monitor".into(), "Settings".into()]));
    // Another slice's items replace them, and a slice with none closes them.
    let at = label(&mut d, MENU, "Games");
    move_to(&mut d, at);
    assert_eq!(sub_labels(&d), Some(vec!["Cards".into()]));
    let at = label(&mut d, MENU, "App 00");
    move_to(&mut d, at);
    assert_eq!(sub_labels(&d), None);
    assert!(d.scene.node(SUBMENU).is_none());
    move_to(&mut d, system);
    let at = label(&mut d, SUBMENU, "Settings");
    assert_eq!(launched(&click(&mut d, at)), ["org.moxon-os.settings"]);
}

#[test]
fn a_click_in_the_middle_or_outside_closes_it() {
    let mut d = pie_desk();
    for at in [AT, (20.0, 780.0)] {
        open_pie(&mut d, AT, 2);
        assert!(launched(&click(&mut d, at)).is_empty());
        assert!(d.menu.is_none(), "a click at {at:?}");
    }
    // Past the ring and beside the open slice's items, too.
    open_pie(&mut d, AT, 2);
    let system = label(&mut d, MENU, "System");
    move_to(&mut d, system);
    let away = (2.0 * AT.0 - system.0, 2.0 * AT.1 - system.1);
    let far = (AT.0 + (away.0 - AT.0) * 3.0, AT.1 + (away.1 - AT.1) * 3.0);
    assert!(launched(&click(&mut d, far)).is_empty());
    assert!(d.menu.is_none());
}

#[test]
fn a_stroke_with_the_button_held_chooses_by_its_direction() {
    let mut d = pie_desk();
    move_to(&mut d, AT);
    let out = d.input(Input::Secondary { pressed: true }).1;
    answer_with(&mut d, &out, apps(2));
    let slice = label(&mut d, MENU, "App 01");
    // Well past the slice.
    move_to(&mut d, (AT.0 + (slice.0 - AT.0) * 3.0, AT.1 + (slice.1 - AT.1) * 3.0));
    let out = d.input(Input::Secondary { pressed: false }).1;
    assert_eq!(launched(&out), ["org.example.a01"]);
    assert!(d.menu.is_none());
}

#[test]
fn a_stroke_can_start_before_the_apps_have_come() {
    let mut d = pie_desk();
    // Where System is, from a pie opened before.
    open_pie(&mut d, AT, 2);
    let system = label(&mut d, MENU, "System");
    key(&mut d, Key::Escape);
    move_to(&mut d, AT);
    let out = d.input(Input::Secondary { pressed: true }).1;
    move_to(&mut d, system);
    answer_with(&mut d, &out, apps(2));
    assert!(sub_labels(&d).is_some(), "System's items, as the pointer's there already");
    let item = label(&mut d, SUBMENU, "Settings");
    move_to(&mut d, item);
    assert_eq!(launched(&d.input(Input::Secondary { pressed: false }).1), ["org.moxon-os.settings"]);
}

#[test]
fn a_click_that_slips_a_little_leaves_it_open() {
    let mut d = pie_desk();
    // By the corner, where the pie moves in and the pointer is on a slice.
    let at = (1275.0, 795.0);
    move_to(&mut d, at);
    let out = d.input(Input::Secondary { pressed: true }).1;
    answer_with(&mut d, &out, apps(2));
    move_to(&mut d, (at.0 - 8.0, at.1 - 8.0));
    assert!(launched(&d.input(Input::Secondary { pressed: false }).1).is_empty());
    assert!(d.menu.is_some());
}

#[test]
fn the_arrow_keys_go_round_it() {
    let mut d = pie_desk();
    open_pie(&mut d, AT, 2);
    assert!(launched(&key(&mut d, Key::Enter)).is_empty(), "nothing's highlighted yet");
    key(&mut d, Key::Right);
    key(&mut d, Key::Down);
    assert_eq!(sub_labels(&d), None, "an arrow doesn't open a slice");
    key(&mut d, Key::Enter);
    assert_eq!(sub_labels(&d).map(|l| l.len()), Some(2), "System's");
    key(&mut d, Key::Left);
    assert_eq!(launched(&key(&mut d, Key::Enter)), ["org.moxon-os.settings"], "round to the last");
    // Escape closes a slice's items, then the pie.
    open_pie(&mut d, AT, 2);
    key(&mut d, Key::Right);
    key(&mut d, Key::Enter);
    key(&mut d, Key::Escape);
    assert!(d.menu.is_some() && sub_labels(&d).is_none());
    key(&mut d, Key::Escape);
    assert!(d.menu.is_none());
}

#[test]
fn it_stays_on_the_screen_with_every_slices_items() {
    let mut d = pie_desk();
    for at in [(2.0, 40.0), (1278.0, 40.0), (2.0, 798.0), (1278.0, 798.0)] {
        open_pie(&mut d, at, 15);
        for i in 0..labels(&d).len() {
            let name = labels(&d)[i].clone();
            let to = label(&mut d, MENU, &name);
            move_to(&mut d, to);
            let m = d.menu.as_ref().unwrap();
            for r in std::iter::once(m.rect).chain(m.sub.as_ref().map(|s| s.rect)) {
                assert!(r.x >= 0.0 && r.x + r.w <= 1280.0, "{name} at {at:?}: {r:?}");
                assert!(r.y >= BAR_HEIGHT && r.y + r.h <= 800.0, "{name} at {at:?}: {r:?}");
            }
        }
        key(&mut d, Key::Escape);
        key(&mut d, Key::Escape);
    }
}

#[test]
fn the_apps_button_opens_it_too_and_a_small_screen_gets_the_list() {
    let mut d = pie_desk();
    let out = click(&mut d, (20.0, 15.0));
    answer_with(&mut d, &out, apps(2));
    assert!(d.menu.as_ref().expect("open").pie.is_some());
    key(&mut d, Key::Escape);
    d.set_screen(640.0, 300.0);
    let out = click(&mut d, (20.0, 15.0));
    answer_with(&mut d, &out, apps(2));
    assert!(d.menu.as_ref().expect("open").pie.is_none());
}

#[test]
fn sleep_and_shut_down_are_on_it() {
    let mut d = pie_desk();
    open_pie(&mut d, AT, 2);
    let at = label(&mut d, MENU, "Shut Down");
    assert!(launched(&click(&mut d, at)).is_empty());
    assert!(d.menu.is_none());
    assert!(d.shown_prompt.is_some(), "it asks first");
}

/// Whether wedge highlight `node` is drawn, in `d`'s draw list now.
fn lit(d: &mut Desktop, node: NodeId) -> bool {
    d.relayout();
    d.draw_list().layers.iter().any(|l| l.paths.iter().any(|p| p.node == node))
}

#[test]
fn whats_under_the_pointer_is_highlighted_in_both_rings() {
    let mut d = pie_desk();
    open_pie(&mut d, AT, 2);
    assert!(!lit(&mut d, MENU + 2));
    let system = label(&mut d, MENU, "System");
    move_to(&mut d, system);
    assert!(lit(&mut d, MENU + 2) && !lit(&mut d, SUBMENU + 2));
    let item = label(&mut d, SUBMENU, "Settings");
    move_to(&mut d, item);
    assert!(lit(&mut d, MENU + 2) && lit(&mut d, SUBMENU + 2));
    move_to(&mut d, system);
    assert!(lit(&mut d, MENU + 2) && !lit(&mut d, SUBMENU + 2));
}

/// The Pi takes a curve's worth of work for every pixel of a path's box, and 20
/// for a blurred one: a category of many apps took it half a second to open.
#[test]
fn a_big_categorys_ring_has_no_big_paths_and_no_ring_has_a_paths_shadow() {
    use crate::scene::Paint;
    for n in [2, 8, 25] {
        let mut d = pie_desk();
        d.set_screen(3440.0, 1440.0);
        let at = (1720.0, 720.0);
        let mut docs = apps(0);
        for i in 0..n {
            let id = format!("org.example.g{i}");
            docs["docs"].as_array_mut().unwrap().push(json!({"id": id, "type": "App", "created": 1,
                "updated": 1, "data": {"id": id, "name": format!("Game {i:02}"), "category": "Games"}}));
        }
        let out = right_click(&mut d, at);
        answer_with(&mut d, &out, docs);
        let games = label(&mut d, MENU, "Games");
        move_to(&mut d, games);
        assert_eq!(sub_labels(&d).expect("open").len(), n + 1);
        let pie = d.menu.as_ref().unwrap().pie.as_ref().unwrap();
        let of = d.menu.as_ref().unwrap().sub.as_ref().unwrap().of;
        let ring = pie.subs[of].as_ref().unwrap().0.clone();
        let list = d.draw_list();
        let paths: Vec<_> = list.layers.iter().flat_map(|l| &l.paths).collect();
        assert!(paths.iter().all(|p| !matches!(p.paint, Paint::Spread { .. })));
        if ring.is_round() {
            let deep = ring.outer - ring.inner;
            for p in &paths {
                assert!(p.rect.w <= 2.0 * deep && p.rect.h <= 2.0 * deep, "{:?} of {ring:?}", p.rect);
            }
        }
        assert_eq!(ring.is_round(), n == 25);
        // The second ring is behind the first, whatever else is restacked.
        d.restack();
        let top = d.scene.top_level();
        let place = |id| top.iter().position(|&t| t == id).expect("shown");
        assert!(place(SUBMENU) < place(MENU));
    }
}
