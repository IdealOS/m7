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

use protocol::computers::Permission;
use protocol::scene::{AskComputerParams, PromptParams};
use protocol::{NodeId, NodeKind, SceneOp};
use serde_json::{Value, json};

use crate::scene::{ROOT, Rect};
use crate::theme;

/// The prompt's scene ids. It's stacked above every other overlay (`Desktop::restack` raises it last).
pub const PROMPT: NodeId = (1 << 40) + 20_000;
/// A list open over the prompt. It's a root child of its own, as a layer's text draws
/// over all its rects, and the list covers the prompt's text.
pub const PROMPT_LIST: NodeId = PROMPT + 5_000;

const CARD_W: f32 = 460.0;
const PAD: f32 = 20.0;
const LINE: f32 = 22.0;
const BUTTON_W: f32 = 120.0;
const BUTTON_H: f32 = 34.0;

/// Which button (or field) a press or key chose.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Choice {
    Allow,
    Deny,
    /// The third button, on the left.
    Other,
    /// A press in text field `i`.
    Field(usize),
    /// Text field `i`'s button, which shows what's typed or hides it again.
    Show(usize),
}

/// Most text fields a prompt has (a recovery code, and a new passphrase typed twice).
pub const MAX_FIELDS: usize = 3;

/// Where the shown prompt's buttons and fields are, for presses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shown {
    pub allow: Rect,
    pub deny: Rect,
    pub other: Option<Rect>,
    pub fields: [Option<Rect>; MAX_FIELDS],
    /// Each field's button that shows what's typed, if it has one.
    pub shows: [Option<Rect>; MAX_FIELDS],
}

impl Shown {
    pub fn hit(&self, x: f32, y: f32) -> Option<Choice> {
        let inside = |r: &Rect| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h;
        if inside(&self.allow) {
            Some(Choice::Allow)
        } else if inside(&self.deny) {
            Some(Choice::Deny)
        } else if self.other.as_ref().is_some_and(inside) {
            Some(Choice::Other)
        } else if let Some(i) = self.shows.iter().position(|s| s.as_ref().is_some_and(inside)) {
            Some(Choice::Show(i))
        } else {
            self.fields.iter().position(|f| f.as_ref().is_some_and(inside)).map(Choice::Field)
        }
    }
}

/// A secret text field in a prompt: its label, how many characters are typed
/// (shown as bullets, never the text, unless it has `words`), and whether it has the focus.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub label: &'static str,
    pub typed: usize,
    pub focused: bool,
    /// What's typed, to show it.
    pub words: Option<String>,
    /// Whether it has a button that shows what's typed or hides it again.
    pub button: bool,
}

pub(crate) fn create(id: NodeId, kind: NodeKind, props: Value) -> SceneOp {
    SceneOp::Create { id, kind, props: props.as_object().cloned().unwrap_or_default() }
}

pub(crate) fn insert(parent: NodeId, child: NodeId) -> SceneOp {
    SceneOp::Insert { parent, child, index: usize::MAX }
}

/// At most `max` characters of `s`, with an ellipsis if cut.
pub(crate) fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_owned()
    } else {
        format!("{}…", s.chars().take(max).collect::<String>())
    }
}

/// What a prompt says: a title, a line under it saying who asks, what would be
/// allowed (one line each), a note, any secret fields, a status line under them
/// (red when it's an error), and its two buttons' labels (an empty `deny` leaves
/// that button out).
#[derive(Debug, Clone, PartialEq)]
pub struct Text {
    pub title: String,
    pub who: String,
    pub asks: Vec<String>,
    pub note: Option<String>,
    pub fields: Vec<Field>,
    pub status: Option<(String, bool)>,
    pub allow: &'static str,
    pub deny: &'static str,
    /// A third button, on the left, and whether it has the focus.
    pub other: Option<(&'static str, bool)>,
}

impl Text {
    /// permd asking for an app, in the app's own (quoted) words.
    pub fn app(p: &PromptParams) -> Text {
        Text {
            title: format!("“{}” would like to", clip(&p.name, 40)),
            who: format!("App id {}", clip(&p.app, 60)),
            asks: p.asks.iter().take(8).map(|a| format!("•  {}", clip(a, 80))).collect(),
            note: p.reason.as_deref().map(|r| format!("It says: “{}”", clip(r, 140))),
            fields: Vec::new(),
            status: None,
            allow: "Allow",
            deny: "Don't allow",
            other: None,
        }
    }

    /// One of the user's other computers, by the name it gives itself.
    pub fn computer(p: &AskComputerParams) -> Text {
        let (ask, note) = match p.permission {
            Permission::Messages => (
                "•  show its messages on this device",
                "Only the conversations you choose on it. You can change this in Settings, under Chat.",
            ),
            Permission::Control => (
                "•  use its mouse and keyboard on this device",
                "You can change this in Settings, under Mouse.",
            ),
        };
        Text {
            title: format!("“{}” would like to", clip(&p.name, 40)),
            who: "One of your computers, which syncs with this one".into(),
            asks: vec![ask.into()],
            note: Some(note.into()),
            fields: Vec::new(),
            status: None,
            allow: "Allow",
            deny: "Don't allow",
            other: None,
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
            fields: Vec::new(),
            status: None,
            allow: "Allow",
            deny: "Don't allow",
            other: None,
        }
    }

    /// The Apps menu's Restart, making sure.
    pub fn restart() -> Text {
        Text {
            title: "Restart?".into(),
            who: "From the Apps menu".into(),
            asks: vec![
                "•  every app quits, and every service stops".into(),
                "•  then the device starts again".into(),
            ],
            note: None,
            fields: Vec::new(),
            status: None,
            allow: "Restart",
            deny: "Cancel",
            other: None,
        }
    }

    /// The Apps menu's Shut Down, making sure. `powers_off`: the device turns
    /// itself off after (a Raspberry Pi), rather than only Moxon stopping (on a Mac).
    pub fn shut_down(powers_off: bool) -> Text {
        Text {
            title: "Shut down?".into(),
            who: "From the Apps menu".into(),
            asks: vec![
                "•  every app quits, and every service stops".into(),
                if powers_off {
                    "•  then the device turns off".into()
                } else {
                    "•  then Moxon closes".into()
                },
            ],
            note: powers_off.then(|| "To start it again, unplug its power and plug it back in.".into()),
            fields: Vec::new(),
            status: None,
            allow: "Shut Down",
            deny: "Cancel",
            other: None,
        }
    }

    /// The battery is low, at `percent`. Only an OK button.
    pub fn low_battery(percent: u8) -> Text {
        Text {
            title: "The battery is low".into(),
            who: format!("{percent}% left"),
            asks: vec!["Plug in the charger soon.".into()],
            note: Some(format!("At {}% the device shuts itself down.", crate::low_battery::CRITICAL)),
            fields: Vec::new(),
            status: None,
            allow: "OK",
            deny: "",
            other: None,
        }
    }

    /// The battery is nearly empty, and the device about to shut down. OK only puts
    /// this away.
    pub fn empty_battery() -> Text {
        Text {
            title: "Shutting down in a minute".into(),
            who: "The battery is nearly empty".into(),
            asks: vec!["Plug in the charger now to keep going.".into()],
            note: Some("Every app quits first, as when you shut down yourself.".into()),
            fields: Vec::new(),
            status: None,
            allow: "OK",
            deny: "",
            other: None,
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
            fields: Vec::new(),
            status: None,
            allow: "OK",
            deny: "",
            other: None,
        }
    }
}

impl Text {
    /// The password vault's passphrase, asked for by `who` (an app id, or `Web`), for
    /// `task`. `typed` is how many characters each field has, and `shown` what's typed in
    /// those whose button shows it; `focus`, which has the
    /// focus (one past the fields is "Forgot It…"); `status`, what happened last.
    /// `can_reset`: whether the backup recovery code can reset it, once that's known.
    pub fn passphrase(
        who: &str,
        task: Vault,
        typed: [usize; MAX_FIELDS],
        shown: [Option<String>; MAX_FIELDS],
        focus: usize,
        status: Option<(String, bool)>,
        can_reset: Option<bool>,
    ) -> Text {
        let field = |i: usize, label| Field {
            label,
            typed: typed[i],
            focused: focus == i,
            words: shown[i].clone(),
            button: true,
        };
        let who = format!("Asked by {}", clip(who, 60));
        match task {
            Vault::SetUp => Text {
                title: "Choose a passphrase for your passwords".into(),
                who,
                asks: vec![
                    "•  it locks every password the vault keeps".into(),
                    "•  at least 8 characters: a few words is best".into(),
                ],
                note: Some(match can_reset {
                    Some(true) => "If you forget it, your backup recovery code can reset it.".into(),
                    _ => "Write it down. Without a recovery code, set up or checked in Settings > \
                          Backup, it can't be reset."
                        .into(),
                }),
                fields: vec![field(0, "Passphrase"), field(1, "Again")],
                status,
                allow: "Set Up",
                deny: "Cancel",
                other: None,
            },
            Vault::Unlock => Text {
                title: "Unlock your passwords".into(),
                who,
                asks: vec!["Type the passphrase for your password vault.".into()],
                note: (can_reset == Some(false)).then(|| {
                    "If you forget it, only a recovery code can reset it. Set one up, or check yours, \
                     in Settings > Backup."
                        .into()
                }),
                fields: vec![field(0, "Passphrase")],
                status,
                allow: "Unlock",
                deny: "Cancel",
                other: (can_reset == Some(true)).then_some(("Forgot It…", focus == 1)),
            },
            Vault::Reset { words } => Text {
                title: "Reset your passphrase".into(),
                who,
                asks: vec![
                    "Type the twelve words of your backup recovery code,".into(),
                    "then a new passphrase. Your saved passwords stay.".into(),
                ],
                note: None,
                fields: vec![
                    Field { words: Some(words), button: false, ..field(0, "Recovery code") },
                    field(1, "New passphrase"),
                    field(2, "Again"),
                ],
                status,
                allow: "Reset",
                deny: "Cancel",
                other: None,
            },
        }
    }
}

/// What a passphrase prompt is for.
#[derive(Debug, Clone, PartialEq)]
pub enum Vault {
    Unlock,
    /// Choosing the first passphrase, typed twice.
    SetUp,
    /// Choosing another with the recovery code; `words` is what's typed of it, shown as
    /// twelve words can't be typed blind.
    Reset {
        words: String,
    },
}

/// How tall a field is, with its label above it.
const FIELD_LABEL: f32 = 20.0;
const FIELD_H: f32 = 34.0;
const FIELD_GAP: f32 = 10.0;
/// How wide a field's button that shows what's typed is.
const SHOW_W: f32 = 36.0;

/// The ops that show prompt `t` on a `w` by `h` screen, with `allow_focused`
/// saying which button has the focus, and where its buttons are.
pub fn ops(t: &Text, w: f32, h: f32, allow_focused: bool) -> (Vec<SceneOp>, Shown) {
    let asks = &t.asks;
    let reason = &t.note;
    let reason_lines = if reason.is_some() { 2.0 } else { 0.0 };
    // What's wrong with a recovery code can take two lines.
    let status_lines = if t.fields.len() > 2 { 2.0 } else { 1.0 };
    let card_h = PAD
        + 26.0
        + 20.0
        + 12.0
        + LINE * asks.len() as f32
        + 8.0
        + LINE * reason_lines
        + (FIELD_LABEL + FIELD_H + FIELD_GAP) * t.fields.len() as f32
        + if t.status.is_some() { LINE * status_lines } else { 0.0 }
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
    let mut text = |ops: &mut Vec<SceneOp>, y: f32, s: &str, size: f32, color: &str, lines: f32| {
        ops.push(create(next, NodeKind::Text, json!({"x": cx + PAD, "y": y, "w": CARD_W - 2.0 * PAD, "h": LINE * lines, "text": s, "size": size, "color": color})));
        ops.push(insert(PROMPT, next));
        next += 1;
    };
    text(&mut ops, y, &t.title, 18.0, "$text", 1.0);
    y += 26.0;
    text(&mut ops, y, &t.who, 13.0, "$muted", 1.0);
    y += 20.0 + 12.0;
    for a in asks {
        text(&mut ops, y, a, 15.0, "$text", 1.0);
        y += LINE;
    }
    y += 8.0;
    if let Some(r) = reason {
        text(&mut ops, y, r, 13.0, "$muted", reason_lines);
        y += LINE * reason_lines;
    }
    let (mut fields, mut shows) = ([None; MAX_FIELDS], [None; MAX_FIELDS]);
    let mut boxes = Vec::new();
    for (i, f) in t.fields.iter().take(MAX_FIELDS).enumerate() {
        text(&mut ops, y, f.label, 13.0, "$muted", 1.0);
        y += FIELD_LABEL;
        let r = Rect { x: cx + PAD, y, w: CARD_W - 2.0 * PAD, h: FIELD_H };
        fields[i] = Some(r);
        shows[i] = f.button.then_some(Rect { x: r.x + r.w - SHOW_W, w: SHOW_W, ..r });
        boxes.push((r, f.clone()));
        y += FIELD_H + FIELD_GAP;
    }
    if let Some((s, error)) = &t.status {
        text(&mut ops, y, s, 13.0, if *error { "$danger" } else { "$muted" }, status_lines);
        y += LINE * status_lines;
    }
    // Each field's box, then its bullets (one per character, up to what fits)
    // and a caret where typing goes.
    for (r, f) in boxes {
        let border = if f.focused { "$focus" } else { "$control-border" };
        ops.push(create(next, NodeKind::Rect, json!({"x": r.x, "y": r.y, "w": r.w, "h": r.h, "color": "$control", "radius": theme::radius::S, "border_color": border, "border_width": if f.focused { 2 } else { 1 }})));
        ops.push(insert(PROMPT, next));
        next += 1;
        let typed = match &f.words {
            // The end of it, where typing goes on.
            Some(w) => w.chars().skip(f.typed.saturating_sub(if f.button { 40 } else { 48 })).collect(),
            None => "•".repeat(f.typed.min(40)),
        };
        let shown = typed + if f.focused { "|" } else { "" };
        let room = r.w - 20.0 - if f.button { SHOW_W - 10.0 } else { 0.0 };
        ops.push(create(next, NodeKind::Text, json!({"x": r.x + 10.0, "y": r.y + 8.0, "w": room, "h": 18, "text": shown, "size": 15, "color": "$text"})));
        ops.push(insert(PROMPT, next));
        next += 1;
        if f.button {
            let eye = if f.words.is_some() { "eye-off" } else { "eye" };
            ops.push(create(next, NodeKind::Icon, json!({"x": r.x + r.w - SHOW_W, "y": r.y, "w": SHOW_W, "h": r.h, "name": eye, "size": 16, "color": "$muted"})));
            ops.push(insert(PROMPT, next));
            next += 1;
        }
    }
    y += 16.0;
    let allow = Rect { x: cx + CARD_W - PAD - BUTTON_W, y, w: BUTTON_W, h: BUTTON_H };
    let deny = if t.deny.is_empty() {
        Rect { x: allow.x, y, w: 0.0, h: 0.0 }
    } else {
        Rect { x: allow.x - 12.0 - BUTTON_W, y, w: BUTTON_W, h: BUTTON_H }
    };
    // With fields, the focus is in them; Return presses the primary button.
    let typing = !t.fields.is_empty();
    let other = t.other.map(|_| Rect { x: cx + PAD, y, w: BUTTON_W, h: BUTTON_H });
    let (other_label, other_focused) = t.other.unwrap_or_default();
    for (r, label, primary, focused) in [
        (other.unwrap_or(deny), other_label, false, other_focused),
        (deny, t.deny, false, !typing && !allow_focused),
        (allow, t.allow, true, !typing && allow_focused),
    ] {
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
    (ops, Shown { allow, deny, other, fields, shows })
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
        let t = Text::about("Notes", Some("org.moxon-os.notes"), Some("0.3.1"));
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
    fn a_passphrase_shows_bullets_and_its_fields_take_presses() {
        let status = Some(("They don't match.".into(), true));
        let t = Text::passphrase(
            "org.moxon-os.passwords",
            Vault::SetUp,
            [5, 0, 0],
            [const { None }; 3],
            0,
            status,
            None,
        );
        let (drawn, shown) = ops(&t, 1280.0, 800.0, false);
        let texts: Vec<&str> = drawn
            .iter()
            .filter_map(|o| match o {
                SceneOp::Create { props, .. } => props.get("text").and_then(Value::as_str),
                _ => None,
            })
            .collect();
        assert!(texts.contains(&"•••••|"), "bullets and the caret, never the text: {texts:?}");
        assert!(texts.contains(&""), "the empty second field");
        assert!(texts.contains(&"They don't match."));
        let (f0, f1) = (shown.fields[0].unwrap(), shown.fields[1].unwrap());
        assert!(f1.y > f0.y && shown.allow.y > f1.y, "fields above the buttons");
        assert_eq!(shown.hit(f1.x + 5.0, f1.y + 5.0), Some(Choice::Field(1)));
        let one = Text::passphrase("Web", Vault::Unlock, [0; 3], [const { None }; 3], 0, None, Some(false));
        assert!(one.note.as_ref().unwrap().contains("Settings"), "says how to get a code");
        let (_, shown) = ops(&one, 1280.0, 800.0, false);
        assert!(shown.fields[1].is_none() && shown.other.is_none());
        assert_eq!(one.allow, "Unlock");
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
