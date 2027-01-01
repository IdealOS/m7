//! The inspector and tools: memory, picking, changing how nodes look, outlines and flashing.

use super::*;

#[test]
fn tools_see_what_each_window_takes_in_the_compositor() {
    let mut d = desk();
    let w = inspected(&mut d);
    let frame = d.apps.frame_of(w).unwrap();
    let memory = |d: &mut Desktop| {
        let r: protocol::scene::InspectWindowsResult =
            serde_json::from_value(answer(&d.call(tool(1, "inspect_windows", json!({}))))).unwrap();
        r.windows.iter().find(|x| x.window == w).unwrap().memory
    };
    let before = memory(&mut d);
    assert_eq!((before.buffer, before.images, before.surfaces), (0, 0, 0), "not drawn buffered yet");
    assert!(before.nodes >= 6, "its five nodes, its content and its frame: {before:?}");

    // The buffer is the renderer's to say, by the root child it drew a layer
    // from: the window's frame. A picture shown twice counts once.
    assert!(d.draw_list().layers.iter().any(|l| l.key.0 == frame), "a layer drawn from its frame");
    d.set_buffer_bytes(HashMap::from([(frame, 4_194_304), (frame + 1000, 1)]));
    let hash = "ab".repeat(32);
    let image = crate::image::Image { width: 4, height: 2, rgba: vec![0; 32] };
    d.images.insert(hash.clone(), Cached::frame(Some(std::sync::Arc::new(image)), None, (4, 2), 0));
    let ops = json!([
        {"op": "create", "id": 20, "type": "image", "props": {"blob": hash}},
        {"op": "create", "id": 21, "type": "image", "props": {"blob": hash}},
        {"op": "insert", "parent": 1, "child": 20, "index": 0},
        {"op": "insert", "parent": 1, "child": 21, "index": 1}
    ]);
    let out = d.call(request(2, "commit", json!({"window": w, "ops": ops}), false));
    assert!(out.iter().any(|o| matches!(o, Out::Respond { result: Ok(_), .. })), "{out:?}");
    let after = memory(&mut d);
    assert_eq!(after.buffer, 4_194_304);
    assert_eq!(after.images, 32);
    assert_eq!(after.nodes, before.nodes + 2);

    // The window's own answers say the same.
    let tree: protocol::scene::InspectTreeResult =
        serde_json::from_value(answer(&d.call(tool(3, "inspect_tree", json!({"window": w}))))).unwrap();
    assert_eq!(tree.window.memory, after);
}

#[test]
fn tools_see_a_windows_tree_with_where_each_node_is_drawn_but_not_secrets() {
    let mut d = desk();
    let w = inspected(&mut d);
    let tree: protocol::scene::InspectTreeResult =
        serde_json::from_value(answer(&d.call(tool(1, "inspect_tree", json!({"window": w}))))).unwrap();
    assert_eq!(tree.window.window, w);
    assert_eq!(tree.window.owner.as_deref(), Some("org.example.test"));
    assert!(tree.window.active);
    assert_eq!(tree.omitted, 0);
    let content = &tree.root;
    assert_eq!((content.id, content.system, content.kind), (1, false, NodeKind::Group));
    let stack = &content.children[0];
    assert_eq!((stack.id, stack.kind), (2, NodeKind::Vstack));
    let [button, field, label, hidden] = &stack.children[..] else { panic!("{:?}", stack.children) };

    // Where layout put them: inside the stack's padding, a gap of 6 apart.
    let s = stack.rect.unwrap();
    let b = button.rect.unwrap();
    let f = field.rect.unwrap();
    assert_eq!((b.x, b.y), (s.x + 10.0, s.y + 10.0));
    assert_eq!(f.y, b.y + b.h + 6.0);
    assert_eq!(button.props["class"], "primary");
    assert!(button.style.font_size > 0.0);
    // The SDK's name for the app function that made a node goes through as it is.
    assert_eq!(stack.props["debug"], "saveForm");

    // A password's text never leaves; long strings are cut short.
    assert!(!field.props.contains_key("value"), "{:?}", field.props);
    let text = label.props["text"].as_str().unwrap();
    assert_eq!(text.chars().count(), 201);
    assert!(text.ends_with('…'));
    // A hidden node is there, but not drawn.
    assert_eq!((hidden.id, hidden.rect), (6, None));

    // By app, or the frontmost window.
    let by_app = answer(&d.call(tool(2, "inspect_tree", json!({"app": "org.example.test"}))));
    assert_eq!(by_app["window"]["window"], w);
    let front = answer(&d.call(tool(3, "inspect_tree", json!({}))));
    assert_eq!(front["window"]["window"], w);
    let none = d.call(tool(4, "inspect_tree", json!({"window": 99})));
    assert!(matches!(&none[..], [Out::Respond { result: Err(e), .. }] if e.code == "not_found"), "{none:?}");
}

#[test]
fn the_tree_says_what_text_needs_and_whether_the_content_takes_more_height() {
    let mut d = desk();
    let tree = |d: &mut Desktop, w: u64| -> protocol::scene::InspectTreeResult {
        serde_json::from_value(answer(&d.call(tool(1, "inspect_tree", json!({"window": w}))))).unwrap()
    };
    // A column of things all their own height, one a button too narrow for its label.
    let fixed = open(
        &mut d,
        1,
        json!([
            {"op": "create", "id": 2, "type": "vstack", "props": {"padding": 10, "align": "start"}},
            {"op": "create", "id": 3, "type": "button", "props": {"label": "A rather long label", "w": 40}},
            {"op": "create", "id": 4, "type": "label", "props": {"text": "Fits"}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1}
        ]),
    );
    let t = tree(&mut d, fixed);
    let [button, label] = &t.root.children[0].children[..] else { panic!("{:?}", t.root) };
    let (b, need) = (button.rect.unwrap(), button.content.unwrap());
    assert_eq!(b.w, 40.0);
    assert!(need.w > 100.0, "the label and the button's padding: {need:?}");
    let (l, need) = (label.rect.unwrap(), label.content.unwrap());
    assert!(need.w <= l.w && need.h <= l.h, "{need:?} in {l:?}");
    assert_eq!(t.root.children[0].content, None, "a stack has no text of its own");
    assert_eq!(t.follows_height, Some(false), "nothing in it grows when the window does");

    // The same with a scroll view taking what's left: it grows with the window.
    let growing = open(
        &mut d,
        2,
        json!([
            {"op": "create", "id": 2, "type": "vstack", "props": {}},
            {"op": "create", "id": 3, "type": "label", "props": {"text": "Title"}},
            {"op": "create", "id": 4, "type": "scroll", "props": {"grow": 1}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1}
        ]),
    );
    assert_eq!(tree(&mut d, growing).follows_height, Some(true));
    // Laying it out taller to see left the window as it was.
    let scroll = global(&d, growing, 4);
    let before = d.scene.layout_rect(scroll);
    tree(&mut d, growing);
    assert_eq!(d.scene.layout_rect(scroll), before);
}

#[test]
fn apps_may_not_inspect_or_change_the_overlay() {
    let mut d = desk();
    let w = inspected(&mut d);
    let label = global(&d, w, 3);
    for method in [
        "inspect_windows",
        "inspect_tree",
        "inspect_at",
        "inspect_overlay",
        "inspect_set",
        "inspect_reset",
        "inspect_background",
        "inspect_source",
        "inspect_pick",
    ] {
        let params = json!({"x": 1, "y": 1, "hover": true, "node": 3, "props": {"label": "Mine now"}});
        let out = d.call(request(1, method, params, false));
        assert!(
            matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == code::PERMISSION_DENIED),
            "{method}: {out:?}"
        );
    }
    assert!(!d.inspector.active());
    assert_eq!(d.prop(label, "label"), Some(&json!("Save")));
}

#[test]
fn an_app_granted_inspect_may_inspect_and_change_other_windows() {
    let mut d = desk();
    let w = inspected(&mut d);
    let inspector = || Some(Sender::App { app: "org.moxon-os.inspector".into(), conn: 8 });
    let ask = |d: &mut Desktop, id: u64, method: &str, params: Value| {
        d.call(Call::Request { id, from: inspector(), method: method.into(), params, stream: false })
    };
    let denied = ask(&mut d, 1, "inspect_tree", json!({"window": w}));
    assert!(
        matches!(&denied[..], [Out::Respond { result: Err(e), .. }] if e.code == code::PERMISSION_DENIED),
        "{denied:?}"
    );
    grant(
        &mut d,
        1,
        json!([{"id": 1, "app": "org.moxon-os.inspector", "capability": "inspect", "granted": 0, "by": "t"}]),
    );
    let tree = answer(&ask(&mut d, 2, "inspect_tree", json!({"window": w})));
    assert_eq!(tree["window"]["window"], w);
    answer(&ask(&mut d, 3, "inspect_set", json!({"window": w, "node": 3, "props": {"label": "Mine"}})));
    assert_eq!(d.prop(global(&d, w, 3), "label"), Some(&json!("Mine")));
    // Screenshots are still for tools only.
    let shot = d.call(Call::Screenshot { id: 4, from: inspector(), params: json!({}), fd: None });
    assert!(
        matches!(&shot[..], [Out::Respond { result: Err(e), .. }] if e.code == code::PERMISSION_DENIED),
        "{shot:?}"
    );
}

fn pick(d: &mut Desktop, id: u64) -> Vec<Out> {
    d.call(Call::Request {
        id,
        from: Some(Sender::Conn(9)),
        method: "inspect_pick".into(),
        params: Value::Null,
        stream: true,
    })
}

#[test]
fn a_pick_takes_the_next_click_on_an_apps_node_instead_of_the_app() {
    let mut d = desk();
    let w = inspected(&mut d);
    let listen = json!([{"op": "listen", "id": 3, "events": ["click"]}]);
    d.call(request(2, "commit", json!({"window": w, "ops": listen}), false));
    assert!(pick(&mut d, 50).is_empty(), "nothing yet: it waits for a click");
    assert!(d.inspector.state.hover, "the hover box shows what a click would pick");

    // A click on the button: picked, and the app hears nothing.
    let button = global(&d, w, 3);
    let at = center(&mut d, button);
    let out = click(&mut d, at);
    let picked: Vec<&Value> = out
        .iter()
        .filter_map(|o| match o {
            Out::Part { id: 50, data } => Some(data),
            _ => None,
        })
        .collect();
    assert_eq!(picked, [&json!({"window": w, "node": 3})], "{out:?}");
    assert!(out.iter().any(|o| matches!(o, Out::Respond { id: 50, result: Ok(Value::Null) })), "it ends");
    assert!(events(&out).is_empty(), "the app got no click: {out:?}");
    assert!(!d.inspector.state.hover, "the hover box goes back off");
    // The next click is the app's again.
    assert_eq!(events(&click(&mut d, at)), [(3, "click".into(), Value::Null)]);

    // A click in the stack's padding picks the stack.
    pick(&mut d, 51);
    let (s, _) = d.scene.screen_rects()[&global(&d, w, 2)];
    let out = click(&mut d, (s.x + 3.0, s.y + 3.0));
    assert!(out.contains(&Out::Part { id: 51, data: json!({"window": w, "node": 2}) }), "{out:?}");
}

#[test]
fn escape_or_cancelling_ends_a_pick_and_the_hover_box_goes_back_as_it_was() {
    let mut d = desk();
    let w = inspected(&mut d);
    pick(&mut d, 60);
    let out = key(&mut d, Key::Escape);
    assert_eq!(out, [Out::Respond { id: 60, result: Ok(Value::Null) }]);
    assert!(!d.inspector.state.hover);

    // With the hover box on already, it stays on after.
    d.set_inspector(protocol::scene::InspectOverlayParams { hover: Some(true), ..Default::default() });
    pick(&mut d, 61);
    assert!(d.call(Call::Cancel { id: 61 }).is_empty(), "a cancelled pick isn't answered");
    assert!(d.inspector.state.hover);
    d.set_inspector(protocol::scene::InspectOverlayParams { hover: Some(false), ..Default::default() });
    let button = global(&d, w, 3);
    let at = center(&mut d, button);
    assert!(click(&mut d, at).iter().all(|o| !matches!(o, Out::Part { id: 61, .. })));

    // A second pick replaces the first, which ends without a node.
    pick(&mut d, 62);
    let out = pick(&mut d, 63);
    assert_eq!(out, [Out::Respond { id: 62, result: Ok(Value::Null) }]);
    let out = click(&mut d, at);
    assert!(out.contains(&Out::Part { id: 63, data: json!({"window": w, "node": 3}) }), "{out:?}");
    assert!(!d.inspector.state.hover, "back as it was before the first");

    // Not streamed: refused.
    let out = d.call(tool(64, "inspect_pick", Value::Null));
    assert!(matches!(&out[..], [Out::Respond { result: Err(_), .. }]), "{out:?}");
}

#[test]
fn tools_change_how_an_apps_node_looks_until_they_reset_it() {
    let mut d = desk();
    let w = inspected(&mut d);
    let button = global(&d, w, 3);
    let tree = |d: &mut Desktop| -> protocol::scene::InspectTreeResult {
        serde_json::from_value(answer(&d.call(tool(1, "inspect_tree", json!({"window": w}))))).unwrap()
    };
    let before = tree(&mut d).root.children[0].children[0].content.unwrap();

    let set = json!({"window": w, "node": 3, "props": {"label": "Save everything", "icon": "save"}});
    let node: protocol::scene::InspectNode =
        serde_json::from_value(answer(&d.call(tool(2, "inspect_set", set)))).unwrap();
    assert_eq!((node.id, node.kind), (3, NodeKind::Button));
    assert_eq!((&node.props["label"], &node.props["icon"]), (&json!("Save everything"), &json!("save")));
    // What the app had: its label, and no icon at all.
    assert_eq!(node.overridden, props(json!({"label": "Save", "icon": null})));
    assert!(node.content.unwrap().w > before.w, "laid out again: {before:?} → {:?}", node.content);
    assert!(d.scene.is_dirty(), "and drawn again");
    assert_eq!(d.prop(button, "label"), Some(&json!("Save everything")));

    // The app keeps the label current: its new value waits, and the inspector's
    // stays. Props the inspector didn't set still change.
    let ops = json!([{"op": "set", "id": 3, "props": {"label": "Saved", "class": "done"}}]);
    let out = d.call(request(2, "commit", json!({"window": w, "ops": ops}), false));
    assert!(matches!(&out[..], [Out::Respond { result: Ok(_), .. }]), "{out:?}");
    assert_eq!(d.prop(button, "label"), Some(&json!("Save everything")));
    assert_eq!(d.prop(button, "class"), Some(&json!("done")));
    let shown = tree(&mut d).root.children[0].children[0].clone();
    assert_eq!(shown.overridden["label"], "Saved", "the app's newest value, kept aside");

    // Resetting the label brings back the app's newest value; the icon stays.
    let r = answer(&d.call(tool(3, "inspect_reset", json!({"window": w, "node": 3, "props": ["label"]}))));
    assert_eq!(r["reset"], 1);
    assert_eq!(d.prop(button, "label"), Some(&json!("Saved")));
    assert_eq!(d.prop(button, "icon"), Some(&json!("save")));
    // Resetting the window takes away the icon the app never had.
    let r = answer(&d.call(tool(4, "inspect_reset", json!({"window": w}))));
    assert_eq!(r["reset"], 1);
    assert_eq!(d.prop(button, "icon"), None);
    assert!(tree(&mut d).root.children[0].children[0].overridden.is_empty());
    let r = answer(&d.call(tool(5, "inspect_reset", json!({"window": w}))));
    assert_eq!(r["reset"], 0, "nothing left to reset");
}

#[test]
fn the_inspector_changes_how_nodes_look_not_what_they_hold() {
    let mut d = desk();
    let w = inspected(&mut d);
    let mut refused = |node: u64, props: Value| -> (String, String) {
        let params = json!({"window": w, "node": node, "props": props});
        match &d.call(tool(9, "inspect_set", params))[..] {
            [Out::Respond { result: Err(e), .. }] => (e.code.clone(), e.message.clone()),
            other => panic!("{props}: {other:?}"),
        }
    };
    let bad = code::BAD_REQUEST.to_owned();
    // A password field's text, a widget's value, a terminal's session: not its to change.
    assert_eq!(refused(4, json!({"secret": false})).0, bad);
    assert_eq!(refused(4, json!({"value": "shown"})).0, bad);
    assert_eq!(refused(3, json!({"pty": 7})).0, bad);
    // Values of the wrong kind, and icons Lucide doesn't have.
    assert_eq!(refused(3, json!({"size": "big"})).0, bad);
    assert_eq!(refused(2, json!({"padding": [1, 2, 3]})).0, bad);
    assert_eq!(refused(2, json!({"padding": [4, "wide"]})).0, bad);
    assert_eq!(refused(2, json!({"gap": "2em"})).0, bad, "px or rem");
    assert_eq!(refused(2, json!({"wrap": "yes"})).0, bad, "wrap is true or false");
    let (code, message) = refused(3, json!({"icon": "no-such-icon"}));
    assert_eq!(code, bad);
    assert!(message.contains("no-such-icon"), "{message}");
    assert_eq!(refused(3, json!({})).0, bad);
    // `name` is an icon node's icon; on anything else it isn't the inspector's.
    assert_eq!(refused(5, json!({"name": "play"})).0, bad);
    // Nodes that aren't there.
    assert_eq!(refused(99, json!({"label": "x"})).0, "not_found");
    // One refused prop refuses the lot.
    assert_eq!(refused(3, json!({"label": "Kept?", "secret": false})).0, bad);
    assert_eq!(d.prop(global(&d, w, 3), "label"), Some(&json!("Save")));
    assert!(d.scene.overridden(global(&d, w, 3)).is_none());
}

#[test]
fn an_icon_nodes_name_is_its_icon_and_can_change_to_another() {
    let mut d = desk();
    let w = open(
        &mut d,
        1,
        json!([
            {"op": "create", "id": 2, "type": "icon", "props": {"name": "music", "size": 20}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0}
        ]),
    );
    let set = |d: &mut Desktop, id: u64, name: &str| {
        d.call(tool(id, "inspect_set", json!({"window": w, "node": 2, "props": {"name": name}})))
    };
    answer(&set(&mut d, 1, "play"));
    assert_eq!(d.prop(global(&d, w, 2), "name"), Some(&json!("play")));
    let out = set(&mut d, 2, "no-such-icon");
    assert!(
        matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == code::BAD_REQUEST),
        "{out:?}"
    );
}

#[test]
fn a_node_the_app_makes_again_starts_without_the_inspectors_props() {
    let mut d = desk();
    let w = inspected(&mut d);
    let set = json!({"window": w, "node": 5, "props": {"text": "Edited", "hidden": true}});
    answer(&d.call(tool(1, "inspect_set", set)));
    let ops = json!([{"op": "create", "id": 5, "type": "label", "props": {"text": "Fresh"}},
                     {"op": "insert", "parent": 2, "child": 5, "index": 2}]);
    let out = d.call(request(2, "commit", json!({"window": w, "ops": ops}), false));
    assert!(matches!(&out[..], [Out::Respond { result: Ok(_), .. }]), "{out:?}");
    let label = global(&d, w, 5);
    assert_eq!(d.prop(label, "text"), Some(&json!("Fresh")));
    assert_eq!(d.prop(label, "hidden"), None);
    assert!(d.scene.overridden(label).is_none());
    // The content area is the app's too, and can be changed.
    answer(&d.call(tool(3, "inspect_set", json!({"window": w, "node": 1, "props": {"padding": 4}}))));
    let r = answer(&d.call(tool(4, "inspect_reset", json!({"window": w}))));
    assert_eq!(r["reset"], 1);
}

#[test]
fn the_nodes_under_a_point_come_outermost_first() {
    let mut d = desk();
    let w = inspected(&mut d);
    let button = global(&d, w, 3);
    let (x, y) = center(&mut d, button);
    let at: protocol::scene::InspectAtResult =
        serde_json::from_value(answer(&d.call(tool(1, "inspect_at", json!({"x": x, "y": y}))))).unwrap();
    assert_eq!(at.window.map(|w| w.window), Some(w));
    let path: Vec<(NodeId, bool)> = at.path.iter().map(|n| (n.id, n.system)).collect();
    // The frame and content area the compositor made, then the app's own.
    let (apps_own, frames): (Vec<_>, Vec<_>) = path.iter().partition(|(_, system)| !system);
    assert_eq!(apps_own.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [1, 2, 3]);
    assert!(!frames.is_empty());
    assert!(at.path.iter().all(|n| n.children.is_empty()));

    let windows: protocol::scene::InspectWindowsResult =
        serde_json::from_value(answer(&d.call(tool(2, "inspect_windows", Value::Null)))).unwrap();
    assert_eq!(windows.windows.len(), 1);
    assert_eq!(windows.windows[0].title, "Test");
}

fn overlay(list: &crate::scene::DrawList) -> Option<&crate::scene::Layer> {
    list.layers.iter().find(|l| l.key == (crate::inspect::OVERLAY, 0))
}

#[test]
fn ctrl_alt_i_boxes_the_node_under_the_pointer_and_labels_it() {
    let mut d = desk();
    let w = inspected(&mut d);
    assert!(overlay(&d.draw_list()).is_none());
    let button = global(&d, w, 3);
    let at = center(&mut d, button);
    d.input(Input::MotionTo { x: at.0, y: at.1 });

    let ctrl_alt = Mods { ctrl: true, alt: true, ..Mods::default() };
    let out = d.input(Input::Key { key: Key::Char('i'), mods: ctrl_alt }).1;
    assert!(out.is_empty(), "the key goes to no app: {out:?}");
    assert!(d.inspector.state.hover);
    assert_eq!(d.inspector.target, Some(global(&d, w, 3)));
    let list = d.draw_list();
    let layer = overlay(&list).expect("an overlay layer");
    // It's drawn last, over everything.
    assert_eq!(list.layers.last().map(|l| l.key), Some(layer.key));
    let (button, _) = d.scene.screen_rects()[&global(&d, w, 3)];
    assert!(layer.quads.iter().any(|q| q.rect == button && q.border_width == 1.0), "the button's edge");
    let texts: Vec<&str> = layer.texts.iter().map(|t| t.text.as_str()).collect();
    assert!(texts.iter().any(|t| t.starts_with("button #3 · ") && t.ends_with(".primary")), "{texts:?}");

    // Over the stack, its padding and the gaps between its children show.
    let stack = global(&d, w, 2);
    let (s, _) = d.scene.screen_rects()[&stack];
    d.input(Input::MotionTo { x: s.x + 3.0, y: s.y + 3.0 });
    assert_eq!(d.inspector.target, Some(stack));
    let list = d.draw_list();
    // Its label starts with the name of the app function that made it.
    let texts: Vec<&str> = overlay(&list).unwrap().texts.iter().map(|t| t.text.as_str()).collect();
    assert!(texts.iter().any(|t| t.starts_with("saveForm: vstack #2 · ")), "{texts:?}");
    let quads = &overlay(&list).unwrap().quads;
    let padding_top = Rect { h: 10.0, ..s };
    assert!(quads.iter().any(|q| q.rect == padding_top), "the top padding band");
    let gaps = quads.iter().filter(|q| q.rect.h == 6.0 && q.rect.w == s.w - 20.0).count();
    assert_eq!(gaps, 2, "between the three drawn children");

    // Over the bare desktop, nothing: boxing the backdrop would tint the screen.
    d.input(Input::MotionTo { x: 1200.0, y: 700.0 });
    assert_eq!(d.inspector.target, None);
    let list = d.draw_list();
    let quads = &overlay(&list).unwrap().quads;
    assert!(quads.iter().all(|q| q.color != crate::inspect::FLASH_FILL && q.rect.w < 1280.0), "{quads:?}");

    // Again turns it off.
    d.input(Input::Key { key: Key::Char('i'), mods: ctrl_alt });
    assert!(!d.inspector.active());
    assert!(overlay(&d.draw_list()).is_none());
}

#[test]
fn outlines_show_every_node_of_the_frontmost_window() {
    let mut d = desk();
    let w = inspected(&mut d);
    let ctrl_alt = Mods { ctrl: true, alt: true, ..Mods::default() };
    d.input(Input::Key { key: Key::Char('o'), mods: ctrl_alt });
    let list = d.draw_list();
    let layer = overlay(&list).unwrap();
    let rects = d.scene.screen_rects();
    for app_id in [2, 3, 4, 5] {
        let (r, _) = rects[&global(&d, w, app_id)];
        assert!(layer.quads.iter().any(|q| q.rect == r && q.border_width == 1.0), "node {app_id}");
    }
    let texts: Vec<&str> = layer.texts.iter().map(|t| t.text.as_str()).collect();
    assert_eq!(texts, ["Inspector: outlines — Ctrl+Alt+I / O / P"]);
}

#[test]
fn flashing_tints_what_a_frame_redraws_for_a_moment() {
    let mut d = desk();
    let w = inspected(&mut d);
    let out = d.call(tool(1, "inspect_overlay", json!({"flash": true})));
    assert_eq!(answer(&out), json!({"hover": false, "outlines": false, "flash": true}));
    let flashes = |d: &mut Desktop| -> Vec<Rect> {
        let list = d.draw_list();
        let quads = &overlay(&list).expect("an overlay layer").quads;
        quads.iter().filter(|q| q.color == crate::inspect::FLASH_FILL).map(|q| q.rect).collect()
    };
    assert!(flashes(&mut d).is_empty(), "nothing redrawn yet");

    // The app changes its button's label: that's what flashes.
    let ops = json!([{"op": "set", "id": 3, "props": {"label": "Saved"}}]);
    d.call(request(2, "commit", json!({"window": w, "ops": ops}), false));
    let shown = flashes(&mut d);
    let (button, _) = d.scene.screen_rects()[&global(&d, w, 3)];
    assert!(!shown.is_empty());
    assert!(shown.iter().all(|r| r.intersect(&button.expand(4.0)).area() > 0.0), "{shown:?} {button:?}");
    // Drawing the flash itself flashes nothing more.
    assert_eq!(flashes(&mut d), shown);

    let now = Instant::now();
    assert!(d.next_wake(now) <= now + Duration::from_millis(300));
    d.tick(now + Duration::from_secs(1));
    assert!(d.scene.is_dirty());
    let left = flashes(&mut d);
    assert!(left.is_empty(), "the flash is over: {left:?}");
}

fn highlight(d: &mut Desktop, id: u64, window: u64, node: u64) -> Vec<Out> {
    d.call(Call::Request {
        id,
        from: Some(Sender::Conn(9)),
        method: "inspect_highlight".into(),
        params: json!({"window": window, "node": node}),
        stream: true,
    })
}

#[test]
fn a_highlight_boxes_the_chosen_node_until_it_ends() {
    let mut d = desk();
    let w = inspected(&mut d);
    assert!(highlight(&mut d, 70, w, 3).is_empty(), "open: it sends nothing");
    assert_eq!(d.inspector.chosen, Some(global(&d, w, 3)));
    let list = d.draw_list();
    let layer = overlay(&list).expect("an overlay layer, with no other part on");
    let (button, _) = d.scene.screen_rects()[&global(&d, w, 3)];
    assert!(layer.quads.iter().any(|q| q.rect == button && q.border_width == 2.0), "the button, edged");
    let texts: Vec<&str> = layer.texts.iter().map(|t| t.text.as_str()).collect();
    assert!(texts.iter().any(|t| t.starts_with("button #3 · ")), "labelled: {texts:?}");
    assert!(!texts.iter().any(|t| t.starts_with("Inspector:")), "no line of parts that are on: {texts:?}");

    // Another takes its place, and the first ends.
    assert_eq!(highlight(&mut d, 71, w, 2), [Out::Respond { id: 70, result: Ok(Value::Null) }]);
    assert_eq!(d.inspector.chosen, Some(global(&d, w, 2)));
    // A node the window hasn't got is refused, and the box stays.
    let out = highlight(&mut d, 72, w, 99);
    assert!(
        matches!(&out[..], [Out::Respond { id: 72, result: Err(e) }] if e.code == "not_found"),
        "{out:?}"
    );
    assert_eq!(d.inspector.chosen, Some(global(&d, w, 2)));

    // Cancelled: gone, unanswered.
    assert!(d.call(Call::Cancel { id: 71 }).is_empty());
    assert_eq!(d.inspector.chosen, None);
    assert!(overlay(&d.draw_list()).is_none());

    // Its window closing ends it.
    highlight(&mut d, 73, w, 3);
    let out = d.call(Call::Cancel { id: 1 });
    assert!(out.contains(&Out::Respond { id: 73, result: Ok(Value::Null) }), "{out:?}");
    assert_eq!(d.inspector.chosen, None);

    // Not streamed: refused.
    let out = d.call(tool(74, "inspect_highlight", json!({"window": w, "node": 3})));
    assert!(matches!(&out[..], [Out::Respond { result: Err(_), .. }]), "{out:?}");
}

/// `inspect_source` reads the code of the app a window belongs to, for tools and
/// an app granted `inspect`; the app read is the window's, never one just named.
#[test]
fn an_apps_source_is_read_only_for_those_who_may_inspect() {
    let mut d = desk();
    let w = inspected(&mut d);
    let file = "apps/test/src/main.ts";
    let reads = |id: u64, file: Option<&str>| Out::ReadSource {
        id,
        app: "org.example.test".into(),
        file: file.map(str::to_owned),
    };
    let ask = |d: &mut Desktop, id: u64, app: &str, params: Value| {
        let from = Some(Sender::App { app: app.into(), conn: 8 });
        d.call(Call::Request { id, from, method: "inspect_source".into(), params, stream: false })
    };
    let refused = |out: &[Out], code: &str| {
        assert!(matches!(out, [Out::Respond { result: Err(e), .. }] if e.code == code), "{code}: {out:?}");
    };
    let inspector = "org.moxon-os.inspector";
    // No grant, or another inspector's capability, isn't enough: nothing's read.
    refused(&ask(&mut d, 1, inspector, json!({"window": w})), code::PERMISSION_DENIED);
    let grants = |capability: &str| json!([{"id": 1, "app": inspector, "capability": capability, "granted": 0, "by": "t"}]);
    grant(&mut d, 1, grants("inspect_data"));
    refused(&ask(&mut d, 2, inspector, json!({"window": w, "file": file})), code::PERMISSION_DENIED);
    grant(&mut d, 2, grants("inspect"));
    assert_eq!(ask(&mut d, 3, inspector, json!({"window": w})), [reads(3, None)]);
    assert_eq!(ask(&mut d, 4, inspector, json!({"window": w, "file": file})), [reads(4, Some(file))]);
    // The grant is the Inspector's alone.
    refused(&ask(&mut d, 5, "org.example.other", json!({"window": w})), code::PERMISSION_DENIED);
    refused(&ask(&mut d, 6, "org.example.test", json!({"window": w})), code::PERMISSION_DENIED);
    // An app with no window open can't be named.
    refused(&ask(&mut d, 7, inspector, json!({"app": "org.example.other"})), "not_found");
    refused(&ask(&mut d, 8, inspector, json!({"window": 99})), "not_found");
    // Tools may.
    assert_eq!(d.call(tool(9, "inspect_source", json!({"window": w}))), [reads(9, None)]);
}

/// A window whose app wasn't installed has no source to read, and says so.
#[test]
fn a_window_of_no_installed_app_has_no_source() {
    let mut d = desk();
    let open = json!({"title": "By hand", "width": 200, "height": 100});
    for (id, from) in [(1, Sender::Conn(5)), (2, Sender::Service("print".into()))] {
        let out = d.call(Call::Request {
            id,
            from: Some(from),
            method: "open_window".into(),
            params: open.clone(),
            stream: true,
        });
        let Some(Out::Part { data, .. }) = out.first() else { panic!("{out:?}") };
        let WindowEvent::Opened { window, .. } = serde_json::from_value(data.clone()).unwrap() else {
            panic!()
        };
        let out = d.call(tool(id + 10, "inspect_source", json!({"window": window})));
        assert!(
            matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == protocol::scene::NO_SOURCE),
            "{out:?}"
        );
    }
}
