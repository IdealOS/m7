//! Permission prompts: the compositor's trusted layer.
//!
//! permd asks with `prompt`; the compositor shows one prompt at a time, in order,
//! over everything: every window, menu and the top bar, all dimmed behind it. No
//! app window can reach the top bar or dim the whole screen, so that is how a
//! real prompt looks different from an app drawing one in its own window. While
//! a prompt is up, it takes all input.
//!
//! The app's own words (its name and its reason) are shown as quotes beside its
//! id, never as the prompt's own text. The compositor asks its own questions the
//! same way: whether a computer that connected to screen sharing may watch
//! ([`Text::viewer`]). "Don't allow" has the focus, so a stray
//! Enter or Space, typed into a window just as the prompt appeared, refuses.

use protocol::scene::PromptParams;
use protocol::{NodeId, NodeKind, SceneOp};
use serde_json::{Value, json};

use crate::scene::{ROOT, Rect};
use crate::theme;

/// The prompt's scene ids. It's stacked above every other overlay (`Desktop::restack` raises it last).
pub const PROMPT: NodeId = (1 << 40) + 20_000;

const CARD_W: f32 = 460.0;
const PAD: f32 = 20.0;
const LINE: f32 = 22.0;
const BUTTON_W: f32 = 120.0;
const BUTTON_H: f32 = 34.0;

/// Which button a press or key chose.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Choice {
    Allow,
    Deny,
}

/// Where the shown prompt's buttons are, for presses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shown {
    pub allow: Rect,
    pub deny: Rect,
}

impl Shown {
    pub fn hit(&self, x: f32, y: f32) -> Option<Choice> {
        let inside = |r: &Rect| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h;
        if inside(&self.allow) {
            Some(Choice::Allow)
        } else if inside(&self.deny) {
            Some(Choice::Deny)
        } else {
            None
        }
    }
}

fn create(id: NodeId, kind: NodeKind, props: Value) -> SceneOp {
    SceneOp::Create { id, kind, props: props.as_object().cloned().unwrap_or_default() }
}

fn insert(parent: NodeId, child: NodeId) -> SceneOp {
    SceneOp::Insert { parent, child, index: usize::MAX }
}

/// At most `max` characters of `s`, with an ellipsis if cut.
fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_owned()
    } else {
        format!("{}…", s.chars().take(max).collect::<String>())
    }
}

/// What a prompt says: a title, a line under it saying who asks, what would be
/// allowed (one line each), a note, and its two buttons' labels (an empty `deny`
/// leaves that button out).
#[derive(Debug, Clone, PartialEq)]
pub struct Text {
    pub title: String,
    pub who: String,
    pub asks: Vec<String>,
    pub note: Option<String>,
    pub allow: &'static str,
    pub deny: &'static str,
}

impl Text {
    /// permd asking for an app, in the app's own (quoted) words.
    pub fn app(p: &PromptParams) -> Text {
        Text {
            title: format!("“{}” would like to", clip(&p.name, 40)),
            who: format!("App id {}", clip(&p.app, 60)),
            asks: p.asks.iter().take(8).map(|a| format!("•  {}", clip(a, 80))).collect(),
            note: p.reason.as_deref().map(|r| format!("It says: “{}”", clip(r, 140))),
            allow: "Allow",
            deny: "Don't allow",
        }
    }

    /// A computer that connected to screen sharing from `address`, asking to watch.
    pub fn viewer(address: &str) -> Text {
        Text {
            title: "Let another computer watch your screen?".into(),
            who: format!("Connected to screen sharing from {}", clip(address, 60)),
            asks: vec![
                "•  see everything on your screen while sharing is on".into(),
                "•  until you stop sharing from the top bar".into(),
            ],
            note: Some("If you don't know this computer, don't allow it.".into()),
            allow: "Allow",
            deny: "Don't allow",
        }
    }

    /// The Apps menu's Shut Down, making sure. `powers_off`: the device turns
    /// itself off after (a Raspberry Pi), rather than only idealos stopping (on a Mac).
    pub fn shut_down(powers_off: bool) -> Text {
        Text {
            title: "Shut down?".into(),
            who: "From the Apps menu".into(),
            asks: vec![
                "•  every app quits, and every service stops".into(),
                if powers_off {
                    "•  then the device turns off".into()
                } else {
                    "•  then idealos closes".into()
                },
            ],
            note: powers_off.then(|| "To start it again, unplug its power and plug it back in.".into()),
            allow: "Shut Down",
            deny: "Cancel",
        }
    }

    /// An app menu's About: the app's name, its id and its version (from its
    /// package.json, as installed). Only an OK button.
    pub fn about(name: &str, app: Option<&str>, version: Option<&str>) -> Text {
        Text {
            title: format!("About {}", clip(name, 40)),
            who: app.map_or_else(|| "Not an installed app".into(), |a| format!("App id {}", clip(a, 60))),
            asks: vec![format!("Version {}", version.map_or_else(|| "unknown".into(), |v| clip(v, 40)))],
            note: None,
            allow: "OK",
            deny: "",
        }
    }
}

/// The ops that show prompt `t` on a `w` by `h` screen, with `allow_focused`
/// saying which button has the focus, and where its buttons are.
pub fn ops(t: &Text, w: f32, h: f32, allow_focused: bool) -> (Vec<SceneOp>, Shown) {
    let asks = &t.asks;
    let reason = &t.note;
    let reason_lines = if reason.is_some() { 2.0 } else { 0.0 };
    let card_h = PAD
        + 26.0
        + 20.0
        + 12.0
        + LINE * asks.len() as f32
        + 8.0
        + LINE * reason_lines
        + 16.0
        + BUTTON_H
        + PAD;
    let (cx, cy) = (((w - CARD_W) / 2.0).max(0.0).round(), ((h - card_h) / 2.0).max(0.0).round());
    let mut ops = vec![
        create(PROMPT, NodeKind::Group, json!({"x": 0, "y": 0, "w": w, "h": h})),
        create(PROMPT + 1, NodeKind::Rect, json!({"w": w, "h": h, "color": "$scrim"})),
        create(
            PROMPT + 2,
            NodeKind::Rect,
            json!({"x": cx, "y": cy, "w": CARD_W, "h": card_h, "color": "$surface", "radius": theme::radius::M, "border_color": "$accent", "border_width": 2}),
        ),
        create(
            PROMPT + 3,
            NodeKind::Rect,
            json!({"x": cx, "y": cy, "w": CARD_W, "h": 6, "color": "$accent", "radius": theme::radius::M}),
        ),
        insert(ROOT, PROMPT),
    ];
    for id in PROMPT + 1..=PROMPT + 3 {
        ops.push(insert(PROMPT, id));
    }
    let mut y = cy + PAD;
    let mut next = PROMPT + 10;
    let mut text = |ops: &mut Vec<SceneOp>, y: f32, s: &str, size: f32, color: &str| {
        ops.push(create(next, NodeKind::Text, json!({"x": cx + PAD, "y": y, "w": CARD_W - 2.0 * PAD, "h": LINE, "text": s, "size": size, "color": color})));
        ops.push(insert(PROMPT, next));
        next += 1;
    };
    text(&mut ops, y, &t.title, 18.0, "$text");
    y += 26.0;
    text(&mut ops, y, &t.who, 13.0, "$muted");
    y += 20.0 + 12.0;
    for a in asks {
        text(&mut ops, y, a, 15.0, "$text");
        y += LINE;
    }
    y += 8.0;
    if let Some(r) = reason {
        text(&mut ops, y, r, 13.0, "$muted");
        y += LINE * reason_lines;
    }
    y += 16.0;
    let allow = Rect { x: cx + CARD_W - PAD - BUTTON_W, y, w: BUTTON_W, h: BUTTON_H };
    let deny = if t.deny.is_empty() {
        Rect { x: allow.x, y, w: 0.0, h: 0.0 }
    } else {
        Rect { x: allow.x - 12.0 - BUTTON_W, y, w: BUTTON_W, h: BUTTON_H }
    };
    for (r, label, primary, focused) in
        [(deny, t.deny, false, !allow_focused), (allow, t.allow, true, allow_focused)]
    {
        if label.is_empty() {
            continue;
        }
        let (fill, ink) = if primary { ("$accent", "$accent-text") } else { ("$control", "$text") };
        let border = if focused { "$focus" } else { "$control-border" };
        ops.push(create(next, NodeKind::Rect, json!({"x": r.x, "y": r.y, "w": r.w, "h": r.h, "color": fill, "radius": theme::radius::S, "border_color": border, "border_width": if focused { 3 } else { 1 }})));
        ops.push(insert(PROMPT, next));
        next += 1;
        ops.push(create(next, NodeKind::Text, json!({"x": r.x, "y": r.y + 8.0, "w": r.w, "h": 18, "text": label, "size": 15, "color": ink, "align": "center"})));
        ops.push(insert(PROMPT, next));
        next += 1;
    }
    (ops, Shown { allow, deny })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(reason: Option<&str>) -> PromptParams {
        PromptParams {
            app: "org.x.photos".into(),
            name: "Photos".into(),
            asks: vec!["read your Image documents".into()],
            reason: reason.map(str::to_owned),
        }
    }

    #[test]
    fn buttons_sit_inside_the_card_and_presses_find_them() {
        let (ops, shown) = ops(&Text::app(&params(Some("to show them"))), 1280.0, 800.0, false);
        assert!(matches!(&ops[0], SceneOp::Create { id: PROMPT, .. }));
        let mid = |r: Rect| (r.x + r.w / 2.0, r.y + r.h / 2.0);
        let (ax, ay) = mid(shown.allow);
        let (dx, dy) = mid(shown.deny);
        assert_eq!(shown.hit(ax, ay), Some(Choice::Allow));
        assert_eq!(shown.hit(dx, dy), Some(Choice::Deny));
        assert_eq!(shown.hit(5.0, 5.0), None, "the dimmed rest takes presses but chooses nothing");
        assert!(shown.deny.x < shown.allow.x);
    }

    #[test]
    fn the_apps_words_are_quoted_and_cut_short() {
        let long = "x".repeat(500);
        let (ops, _) = ops(&Text::app(&params(Some(&long))), 1280.0, 800.0, false);
        let texts: Vec<String> = ops
            .iter()
            .filter_map(|o| match o {
                SceneOp::Create { props, .. } => props.get("text").and_then(Value::as_str).map(str::to_owned),
                _ => None,
            })
            .collect();
        assert_eq!(texts[0], "“Photos” would like to");
        assert_eq!(texts[1], "App id org.x.photos");
        assert!(texts.iter().any(|t| t.starts_with("It says: “") && t.chars().count() < 160));
    }

    #[test]
    fn an_about_has_only_its_ok_button() {
        let t = Text::about("Notes", Some("org.idealos.notes"), Some("0.3.1"));
        assert_eq!((t.title.as_str(), t.asks[0].as_str()), ("About Notes", "Version 0.3.1"));
        let (ops, shown) = ops(&t, 1280.0, 800.0, true);
        let labels: Vec<&str> = ops
            .iter()
            .filter_map(|o| match o {
                SceneOp::Create { props, .. } => props.get("text").and_then(Value::as_str),
                _ => None,
            })
            .collect();
        assert!(labels.contains(&"OK") && !labels.contains(&""));
        assert_eq!(shown.hit(shown.deny.x, shown.deny.y), Some(Choice::Allow), "no Deny to hit");
        assert_eq!(Text::about("Counter", None, None).asks, ["Version unknown"]);
    }

    #[test]
    fn a_viewer_is_asked_about_by_its_address() {
        let t = Text::viewer("192.168.1.30:51234");
        assert_eq!(t.who, "Connected to screen sharing from 192.168.1.30:51234");
        let (ops, shown) = ops(&t, 1280.0, 800.0, false);
        assert!(matches!(&ops[0], SceneOp::Create { id: PROMPT, .. }));
        assert!(shown.deny.x < shown.allow.x, "Don't allow comes first, and has the focus");
    }
}
