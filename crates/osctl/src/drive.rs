//! `osctl inspect click|type|key|action|scroll|drag|move`: drive the desktop as a
//! person would, through the compositor's `inspect_input` (only a compositor
//! started with `--inject` takes it: hosted, or on a device whose dev
//! `/data/session.conf` adds it).
//!
//! Points are on screen, in logical pixels, or with `--app ID` / `--window N`
//! from that window's top-left corner (its frame's, title bar included). A click
//! can also aim at a node: `--node N` (as `inspect tree` numbers them) or
//! `--text T`, the node whose text, label or title is T (or, failing that,
//! contains it), clicked in the middle of what's visible of it.
//!
//! `action ID` asks for an action (`undo`, `close-window`, `mail.archive`) whatever
//! its keys are, so a script keeps working when they change. It says who did it, and
//! for closing and quitting what the app answered; that nothing did it is an error.
//! Each command
//! waits `--settle MS` (150 unless told) after the compositor's answer, so an app
//! has drawn what the input changed before a following `osctl screenshot`.

use bus_client::Client;
use protocol::scene::{
    ActionBy, ActionDone, CloseOutcome, InputButton, InputEvent, InputMods, InspectInputParams,
    InspectInputResult, InspectNode, InspectRect, InspectTreeParams, InspectTreeResult, SERVICE, method,
};
use serde_json::Value;

/// How long to wait after the answer unless `--settle` says.
const SETTLE_MS: u64 = 150;
/// Props a node's text may be in, for `--text`.
const TEXT_PROPS: &[&str] = &["text", "label", "title", "placeholder"];

/// Where a click or scroll goes.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// A point: on screen, or from the picked window's corner.
    Point(f32, f32),
    /// The middle of a node, by its number.
    Node(u64),
    /// The middle of the node showing this text.
    Text(String),
}

/// One command, ready to resolve against the screen and send.
#[derive(Debug, Clone, PartialEq)]
pub struct Drive {
    pub action: Action,
    /// The window points and nodes are in: `--window N` or `--app ID`.
    pub pick: InspectTreeParams,
    pub settle_ms: u64,
    /// `--pace MS` (drag only): each step its own request, this far apart, so the
    /// screen shows the drag as a hand's would be (0: all in one request).
    pub pace_ms: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Click { target: Target, button: InputButton, count: u32, mods: Option<InputMods> },
    Move { target: Target },
    Type { text: String },
    Key { key: String, mods: Option<InputMods> },
    Do { action: String },
    Scroll { dx: f32, dy: f32, at: Option<Target> },
    Drag { from: Target, to: Target, steps: u32 },
}

/// Whether `sub` is one of these commands.
pub fn handles(sub: &str) -> bool {
    matches!(sub, "click" | "move" | "type" | "key" | "action" | "scroll" | "drag")
}

pub fn parse(sub: &str, positional: &[String], flags: &[(String, String)]) -> Result<Drive, String> {
    let flag = |name: &str| flags.iter().find(|(f, _)| f == name).map(|(_, v)| v.as_str());
    let allowed = |names: &[&str]| match flags.iter().find(|(f, _)| !names.contains(&f.as_str())) {
        Some((f, _)) => Err(format!("inspect {sub} has no --{f}")),
        None => Ok(()),
    };
    let yes = |name: &str| match flag(name) {
        None | Some("no") => Ok(false),
        Some("yes") => Ok(true),
        Some(other) => Err(format!("--{name} takes yes or no, not {other}")),
    };
    let window = flag("window")
        .map(|w| w.parse().map_err(|_| format!("--window must be a window number, not {w}")))
        .transpose()?;
    let app = flag("app").map(str::to_owned);
    if window.is_some() && app.is_some() {
        return Err("give --window or --app, not both".into());
    }
    let pick = InspectTreeParams { window, app };
    let settle_ms = match flag("settle") {
        None => SETTLE_MS,
        Some(s) => s.parse().map_err(|_| format!("--settle takes milliseconds, not {s}"))?,
    };
    let num = |s: &String| s.parse::<f32>().map_err(|_| format!("not a number: {s}"));
    // A point from the arguments, or a node from --node / --text.
    let target = |pos: &[String]| -> Result<Target, String> {
        match (pos, flag("node"), flag("text")) {
            ([x, y], None, None) => Ok(Target::Point(num(x)?, num(y)?)),
            ([], Some(n), None) => Ok(Target::Node(
                n.trim_start_matches('#').parse().map_err(|_| format!("not a node number: {n}"))?,
            )),
            ([], None, Some(t)) if !t.is_empty() => Ok(Target::Text(t.to_owned())),
            _ => Err(format!("inspect {sub} takes X Y, --node N or --text T")),
        }
    };
    let action = match sub {
        "click" => {
            allowed(&["window", "app", "node", "text", "right", "double", "mods", "settle"])?;
            Action::Click {
                target: target(positional)?,
                button: if yes("right")? { InputButton::Secondary } else { InputButton::Primary },
                count: if yes("double")? { 2 } else { 1 },
                mods: flag("mods").map(mods).transpose()?,
            }
        }
        "move" => {
            allowed(&["window", "app", "node", "text", "settle"])?;
            Action::Move { target: target(positional)? }
        }
        "type" => {
            allowed(&["settle"])?;
            if positional.is_empty() {
                return Err("inspect type takes the text to type".into());
            }
            Action::Type { text: positional.join(" ") }
        }
        "key" => {
            allowed(&["mods", "settle"])?;
            let [key] = positional else {
                return Err("inspect key takes one key: enter, tab, a, ...".into());
            };
            Action::Key { key: key.clone(), mods: flag("mods").map(mods).transpose()? }
        }
        "action" => {
            allowed(&["window", "app", "settle"])?;
            let [action] = positional else {
                return Err("inspect action takes one action: undo, close-window, mail.archive, ...".into());
            };
            Action::Do { action: action.clone() }
        }
        "scroll" => {
            allowed(&["window", "app", "node", "text", "settle"])?;
            let (d, rest) = positional.split_at(positional.len().min(2));
            let [dx, dy] = d else {
                return Err("inspect scroll takes DX DY, then X Y if not where the pointer is".into());
            };
            let at = if rest.is_empty() && flag("node").is_none() && flag("text").is_none() {
                None
            } else {
                Some(target(rest)?)
            };
            Action::Scroll { dx: num(dx)?, dy: num(dy)?, at }
        }
        "drag" => {
            allowed(&["window", "app", "steps", "settle", "pace"])?;
            let [x1, y1, x2, y2] = positional else { return Err("inspect drag takes X1 Y1 X2 Y2".into()) };
            let steps = match flag("steps") {
                None => 8,
                Some(s) => {
                    s.parse().ok().filter(|n| (1..=200).contains(n)).ok_or("--steps takes 1 to 200")?
                }
            };
            Action::Drag {
                from: Target::Point(num(x1)?, num(y1)?),
                to: Target::Point(num(x2)?, num(y2)?),
                steps,
            }
        }
        other => return Err(format!("unknown inspect subcommand {other}")),
    };
    let pace_ms = match flag("pace") {
        None => 0,
        Some(s) => s.parse().ok().filter(|n| *n <= 1000).ok_or("--pace takes 0 to 1000 milliseconds")?,
    };
    Ok(Drive { action, pick, settle_ms, pace_ms })
}

/// `cmd,shift` → Command and Shift held.
fn mods(s: &str) -> Result<InputMods, String> {
    let mut m = InputMods::default();
    for part in s.split(',').filter(|p| !p.is_empty()) {
        match part {
            "cmd" | "logo" | "super" => m.logo = true,
            "ctrl" => m.ctrl = true,
            "alt" | "option" => m.alt = true,
            "shift" => m.shift = true,
            other => return Err(format!("no modifier {other}: cmd, ctrl, alt or shift")),
        }
    }
    Ok(m)
}

pub async fn run(bus: &Client, d: Drive) -> Result<String, String> {
    let picked = d.pick.window.is_some() || d.pick.app.is_some();
    let needs_tree = picked
        || matches!(&d.action, Action::Click { target: Target::Node(_) | Target::Text(_), .. })
        || matches!(&d.action, Action::Move { target: Target::Node(_) | Target::Text(_) })
        || matches!(&d.action, Action::Scroll { at: Some(Target::Node(_) | Target::Text(_)), .. });
    let tree: Option<InspectTreeResult> = if needs_tree {
        let v = bus
            .request(SERVICE, method::INSPECT_TREE, serde_json::to_value(&d.pick).expect("serializes"))
            .await
            .map_err(|e| e.to_string())?;
        Some(serde_json::from_value(v).map_err(|e| format!("the compositor answered oddly: {e}"))?)
    } else {
        None
    };
    let (events, mut said) = events(&d.action, tree.as_ref().filter(|_| picked), tree.as_ref())?;
    for (n, batch) in batches(events, d.pace_ms).into_iter().enumerate() {
        if n > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(d.pace_ms)).await;
        }
        let v = bus
            .request(
                SERVICE,
                method::INSPECT_INPUT,
                serde_json::to_value(InspectInputParams { events: batch }).expect("serializes"),
            )
            .await
            .map_err(|e| e.to_string())?;
        let r: InspectInputResult =
            serde_json::from_value(v).map_err(|e| format!("the compositor answered oddly: {e}"))?;
        for done in &r.actions {
            said = did(done)?;
        }
    }
    if d.settle_ms > 0 {
        tokio::time::sleep(std::time::Duration::from_millis(d.settle_ms)).await;
    }
    Ok(said)
}

/// What became of an action, in words.
fn did(done: &ActionDone) -> Result<String, String> {
    let name = &done.action;
    let by = match done.by {
        ActionBy::Widget => "the focused widget",
        ActionBy::App => "the app",
        ActionBy::System => "the system",
        ActionBy::None => return Err(format!("nothing did {name}")),
    };
    Ok(match done.close {
        None => format!("{name}: {by} did it"),
        Some(CloseOutcome::Done) => format!("{name}: done"),
        Some(CloseOutcome::Timeout) => format!("{name}: timeout, so the system closed it"),
        Some(CloseOutcome::Holding) => format!("{name}: holding"),
        Some(CloseOutcome::Refuse) => format!("{name}: refuse"),
    })
}

/// The events `action` stands for, with points made absolute (from `window`'s
/// corner, when one was picked) and nodes found in `tree`; and what to print.
pub fn events(
    action: &Action,
    window: Option<&InspectTreeResult>,
    tree: Option<&InspectTreeResult>,
) -> Result<(Vec<InputEvent>, String), String> {
    let at = |t: &Target| -> Result<(f32, f32), String> {
        match t {
            Target::Point(x, y) => Ok(match window {
                Some(w) => (w.window.rect.x + x, w.window.rect.y + y),
                None => (*x, *y),
            }),
            Target::Node(id) => {
                let root = &tree.ok_or("no tree to find the node in")?.root;
                let n = find(root, &|n| n.id == *id && !n.system)
                    .first()
                    .copied()
                    .ok_or_else(|| format!("no node #{id} in that window"))?;
                middle(n).ok_or_else(|| format!("node #{id} isn't drawn"))
            }
            Target::Text(text) => middle(by_text(&tree.ok_or("no tree to search")?.root, text)?)
                .ok_or_else(|| format!("the node showing {text:?} isn't drawn")),
        }
    };
    let place = |(x, y): (f32, f32)| format!("({x:.0}, {y:.0})");
    Ok(match action {
        Action::Click { target, button, count, mods } => {
            let (x, y) = at(target)?;
            let count = (*count > 1).then_some(*count);
            (
                vec![InputEvent::Click { x, y, button: *button, count, mods: *mods }],
                format!("clicked at {}", place((x, y))),
            )
        }
        Action::Move { target } => {
            let (x, y) = at(target)?;
            (vec![InputEvent::Move { x, y }], format!("moved to {}", place((x, y))))
        }
        Action::Type { text } => (
            vec![InputEvent::Text { text: text.clone() }],
            format!("typed {} characters", text.chars().count()),
        ),
        Action::Key { key, mods } => {
            (vec![InputEvent::Key { key: key.clone(), mods: *mods }], format!("pressed {key}"))
        }
        Action::Do { action } => {
            let window = window.map(|w| w.window.window);
            (vec![InputEvent::Action { action: action.clone(), window }], action.clone())
        }
        Action::Scroll { dx, dy, at: target } => {
            let p = target.as_ref().map(&at).transpose()?;
            let e = InputEvent::Scroll { x: p.map(|p| p.0), y: p.map(|p| p.1), dx: *dx, dy: *dy };
            (vec![e], format!("scrolled {dx}, {dy}"))
        }
        Action::Drag { from, to, steps } => {
            let (a, b) = (at(from)?, at(to)?);
            let mut ev =
                vec![InputEvent::Move { x: a.0, y: a.1 }, InputEvent::Down { button: InputButton::Primary }];
            for i in 1..=*steps {
                let t = i as f32 / *steps as f32;
                ev.push(InputEvent::Move { x: a.0 + (b.0 - a.0) * t, y: a.1 + (b.1 - a.1) * t });
            }
            ev.push(InputEvent::Up { button: InputButton::Primary });
            (ev, format!("dragged from {} to {}", place(a), place(b)))
        }
    })
}

/// The requests to send `events` in: all in one unpaced, else the press (with the
/// move to where it starts) and then each event alone.
fn batches(mut events: Vec<InputEvent>, pace_ms: u64) -> Vec<Vec<InputEvent>> {
    if pace_ms == 0 || events.len() <= 2 {
        return vec![events];
    }
    let rest = events.split_off(2);
    std::iter::once(events).chain(rest.into_iter().map(|e| vec![e])).collect()
}

/// Every node under (and including) `n` that `keep` keeps, in tree order.
fn find<'a>(n: &'a InspectNode, keep: &dyn Fn(&InspectNode) -> bool) -> Vec<&'a InspectNode> {
    let mut out = Vec::new();
    if keep(n) {
        out.push(n);
    }
    for c in &n.children {
        out.extend(find(c, keep));
    }
    out
}

fn text_of(n: &InspectNode) -> Option<&str> {
    TEXT_PROPS.iter().find_map(|p| n.props.get(*p).and_then(Value::as_str))
}

/// The one drawn node showing `text`: exactly, or else containing it. Several
/// matches are an error naming them, so a script never clicks a guess.
fn by_text<'a>(root: &'a InspectNode, text: &str) -> Result<&'a InspectNode, String> {
    let drawn = |n: &InspectNode| n.rect.is_some();
    let exact = find(root, &|n| drawn(n) && text_of(n) == Some(text));
    let found = if exact.is_empty() {
        find(root, &|n| drawn(n) && text_of(n).is_some_and(|t| t.contains(text)))
    } else {
        exact
    };
    match &found[..] {
        [] => Err(format!("no node shows {text:?}")),
        [one] => Ok(one),
        many => {
            let names: Vec<String> =
                many.iter().map(|n| format!("#{} {:?}", n.id, text_of(n).unwrap_or_default())).collect();
            Err(format!("{} nodes show {text:?}: {}; aim with --node N", many.len(), names.join(", ")))
        }
    }
}

/// The middle of what's visible of `n` (its rect within its clip), if any is.
fn middle(n: &InspectNode) -> Option<(f32, f32)> {
    let r = n.rect?;
    let r = match n.clip {
        Some(c) => intersect(r, c)?,
        None => r,
    };
    Some((r.x + r.w / 2.0, r.y + r.h / 2.0))
}

fn intersect(a: InspectRect, b: InspectRect) -> Option<InspectRect> {
    let (x0, y0) = (a.x.max(b.x), a.y.max(b.y));
    let (x1, y1) = ((a.x + a.w).min(b.x + b.w), (a.y + a.h).min(b.y + b.h));
    (x1 > x0 && y1 > y0).then_some(InspectRect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(id: u64, kind: &str, rect: Option<[f32; 4]>, props: Value, children: Vec<Value>) -> Value {
        let mut n = json!({"id": id, "type": kind, "props": props,
            "style": {"color": "#000000ff", "font_family": ["Inter"], "font_size": 14, "font_weight": 400},
            "children": children});
        if let Some([x, y, w, h]) = rect {
            n["rect"] = json!({"x": x, "y": y, "w": w, "h": h});
        }
        n
    }

    /// A window at (100, 50) with tabs "Layout" and "Bus", a hidden "Bus row"
    /// label, and a button half scrolled out of view.
    fn tree() -> InspectTreeResult {
        let mut cut = node(6, "button", Some([110.0, 300.0, 80.0, 40.0]), json!({"label": "Save"}), vec![]);
        cut["clip"] = json!({"x": 100, "y": 280, "w": 300, "h": 40});
        let root = node(
            1,
            "group",
            Some([100.0, 80.0, 400.0, 300.0]),
            json!({}),
            vec![
                node(2, "button", Some([110.0, 90.0, 80.0, 30.0]), json!({"label": "Layout"}), vec![]),
                node(3, "button", Some([200.0, 90.0, 60.0, 30.0]), json!({"label": "Bus"}), vec![]),
                node(4, "label", None, json!({"text": "Bus row"}), vec![]),
                node(5, "label", Some([110.0, 200.0, 90.0, 20.0]), json!({"text": "Logs for Bus"}), vec![]),
                cut,
            ],
        );
        serde_json::from_value(json!({
            "window": {"window": 9, "title": "T", "rect": {"x": 100, "y": 50, "w": 400, "h": 330},
                       "workspace": 1, "active": true},
            "root": root,
        }))
        .unwrap()
    }

    fn flags(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn an_action_goes_to_the_picked_window_and_says_what_came_of_it() {
        let d = parse("action", &args("mail.archive"), &flags(&[("app", "org.x")])).unwrap();
        let t = tree();
        let action = |window| InputEvent::Action { action: "mail.archive".into(), window };
        assert_eq!(events(&d.action, Some(&t), Some(&t)).unwrap().0, [action(Some(9))]);
        assert_eq!(events(&d.action, None, None).unwrap().0, [action(None)]);
        assert!(parse("action", &[], &[]).is_err());
        assert!(parse("action", &args("undo"), &flags(&[("mods", "cmd")])).is_err());
        let done = |by, close| did(&ActionDone { action: "close-window".into(), by, close });
        assert_eq!(done(ActionBy::System, Some(CloseOutcome::Holding)).unwrap(), "close-window: holding");
        assert_eq!(done(ActionBy::App, None).unwrap(), "close-window: the app did it");
        assert!(done(ActionBy::None, None).is_err());
    }

    #[test]
    fn clicks_aim_at_a_point_a_node_or_text() {
        let d = parse("click", &[], &flags(&[("app", "org.x"), ("text", "Bus"), ("double", "yes")])).unwrap();
        assert_eq!(d.pick.app.as_deref(), Some("org.x"));
        assert_eq!(
            d.action,
            Action::Click {
                target: Target::Text("Bus".into()),
                button: InputButton::Primary,
                count: 2,
                mods: None
            }
        );
        assert_eq!(d.settle_ms, SETTLE_MS);
        let d = parse(
            "click",
            &args("10 20"),
            &flags(&[("right", "yes"), ("mods", "cmd,shift"), ("settle", "0")]),
        )
        .unwrap();
        let Action::Click { target, button, mods, .. } = d.action else { panic!() };
        assert_eq!((target, button), (Target::Point(10.0, 20.0), InputButton::Secondary));
        assert_eq!(mods, Some(InputMods { logo: true, shift: true, ..Default::default() }));
        assert_eq!(d.settle_ms, 0);
        assert!(parse("click", &args("10"), &[]).is_err());
        assert!(parse("click", &args("10 20"), &flags(&[("text", "Bus")])).is_err(), "one target");
        assert!(parse("click", &[], &flags(&[("app", "a"), ("window", "2"), ("node", "3")])).is_err());
        assert!(parse("key", &args("a"), &flags(&[("mods", "hyper")])).is_err());
        assert!(parse("type", &[], &[]).is_err());
        assert_eq!(
            parse("type", &args("hello  there"), &[]).unwrap().action,
            Action::Type { text: "hello there".into() }
        );
        assert_eq!(
            parse("scroll", &args("0 -40"), &[]).unwrap().action,
            Action::Scroll { dx: 0.0, dy: -40.0, at: None }
        );
        assert!(handles("drag") && !handles("tree"));
    }

    #[test]
    fn text_finds_the_one_drawn_node_exact_before_partial() {
        let t = tree();
        // "Bus" is exactly one tab's label; the hidden "Bus row" and "Logs for Bus" don't count.
        let (ev, said) = events(
            &Action::Click {
                target: Target::Text("Bus".into()),
                button: InputButton::Primary,
                count: 1,
                mods: None,
            },
            None,
            Some(&t),
        )
        .unwrap();
        assert_eq!(
            ev,
            vec![InputEvent::Click {
                x: 230.0,
                y: 105.0,
                button: InputButton::Primary,
                count: None,
                mods: None
            }]
        );
        assert_eq!(said, "clicked at (230, 105)");
        // A partial match when nothing matches exactly.
        assert_eq!(by_text(&t.root, "Logs").unwrap().id, 5);
        let err = by_text(&t.root, "a").unwrap_err();
        assert!(err.contains("nodes show") && err.contains("#2"), "{err}");
        assert!(by_text(&t.root, "Nope").is_err());
    }

    #[test]
    fn nodes_are_clicked_in_the_middle_of_what_shows_and_points_from_the_window() {
        let t = tree();
        let click = |target| Action::Click { target, button: InputButton::Primary, count: 1, mods: None };
        // Only its top 20 points show above the clip's bottom edge (320).
        let (ev, _) = events(&click(Target::Node(6)), None, Some(&t)).unwrap();
        assert_eq!(
            ev,
            vec![InputEvent::Click {
                x: 150.0,
                y: 310.0,
                button: InputButton::Primary,
                count: None,
                mods: None
            }]
        );
        assert!(events(&click(Target::Node(4)), None, Some(&t)).unwrap_err().contains("isn't drawn"));
        assert!(events(&click(Target::Node(99)), None, Some(&t)).is_err());
        // With a window picked, points start at its corner.
        let (ev, _) = events(&click(Target::Point(10.0, 5.0)), Some(&t), Some(&t)).unwrap();
        assert_eq!(
            ev,
            vec![InputEvent::Click {
                x: 110.0,
                y: 55.0,
                button: InputButton::Primary,
                count: None,
                mods: None
            }]
        );
    }

    #[test]
    fn a_drag_presses_moves_in_steps_and_lets_go() {
        let (ev, _) = events(
            &Action::Drag { from: Target::Point(0.0, 0.0), to: Target::Point(10.0, 20.0), steps: 2 },
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            ev,
            vec![
                InputEvent::Move { x: 0.0, y: 0.0 },
                InputEvent::Down { button: InputButton::Primary },
                InputEvent::Move { x: 5.0, y: 10.0 },
                InputEvent::Move { x: 10.0, y: 20.0 },
                InputEvent::Up { button: InputButton::Primary },
            ]
        );
    }

    #[test]
    fn a_paced_drag_sends_the_press_then_each_step_alone() {
        let (ev, _) = events(
            &Action::Drag { from: Target::Point(0.0, 0.0), to: Target::Point(10.0, 20.0), steps: 2 },
            None,
            None,
        )
        .unwrap();
        assert_eq!(batches(ev.clone(), 0), vec![ev.clone()]);
        let paced = batches(ev.clone(), 16);
        assert_eq!(paced.iter().map(Vec::len).collect::<Vec<_>>(), vec![2, 1, 1, 1]);
        assert_eq!(paced.concat(), ev);
        let d =
            parse("drag", &["0", "0", "1", "1"].map(String::from), &[("pace".into(), "16".into())]).unwrap();
        assert_eq!(d.pace_ms, 16);
        assert!(parse("click", &["0", "0"].map(String::from), &[("pace".into(), "16".into())]).is_err());
    }
}
