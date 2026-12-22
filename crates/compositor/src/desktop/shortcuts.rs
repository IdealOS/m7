//! The shortcut sheet (`show-shortcuts`): what the top window's app does and what
//! the system does, with the keys that ask for each now. And the same list of the
//! app's actions for the assistant, which finds them by name and runs them.

use protocol::keymap::{Action, ActionKind, Standard};
use protocol::scene::{ActionBy, ActionDone, RunActionParams, WindowAction, WindowActionsResult};
use serde::Deserialize;

use super::*;
use crate::apps::{ACTIONS, AppAction};

/// The sheet's root node; its rows follow.
pub(super) const SHORTCUTS: NodeId = (1 << 40) + 40_000;
const ROW_H: f32 = 22.0;
const COLUMN_W: f32 = 300.0;
/// Between columns, and around them all.
const GAP: f32 = 24.0;
const PAD: f32 = 20.0;
const TEXT: f32 = 13.0;
/// How far the sheet keeps from the screen's edges.
const MARGIN: f32 = 16.0;

/// One line of the sheet.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Line {
    Heading(String),
    Item { label: String, keys: Option<String>, enabled: bool },
}

/// `sections` in at most `most` columns of at most `rows` lines: as few columns as
/// they fit in, then as short as that allows. One longer than a column goes on in
/// the next, and what doesn't fit at all is left out.
fn columns(sections: &[Vec<Line>], rows: usize, most: usize) -> Vec<Vec<Line>> {
    let total: usize = sections.iter().map(Vec::len).sum();
    let fill = |rows: usize| {
        let mut columns: Vec<Vec<Line>> = vec![Vec::new()];
        for section in sections {
            let left = rows - columns.last().map_or(0, Vec::len);
            // One that would fit in a column of its own isn't split.
            if section.len() + 1 > left && section.len() <= rows && left < rows {
                columns.push(Vec::new());
            }
            for (i, line) in section.iter().enumerate() {
                let column = columns.last_mut().expect("there's one");
                // A space above a heading.
                if i == 0 && !column.is_empty() {
                    column.push(Line::Heading(String::new()));
                }
                if column.len() >= rows {
                    columns.push(Vec::new());
                }
                columns.last_mut().expect("there's one").push(line.clone());
            }
        }
        columns
    };
    let rows = rows.max(1);
    let most = most.max(1);
    for count in 1..=most {
        for rows in total.div_ceil(count).max(1)..=rows {
            let filled = fill(rows);
            if filled.len() <= count {
                return filled;
            }
        }
    }
    let mut filled = fill(rows);
    filled.truncate(most);
    filled
}

impl Desktop {
    /// Show the sheet, or put it away if it's up.
    pub(super) fn toggle_shortcuts(&mut self) {
        if self.hide_shortcuts() {
            return;
        }
        self.close_menu();
        let sections = self.shortcut_sections();
        let (sw, sh) = self.seat.bounds();
        let rows = ((sh - 2.0 * (MARGIN + PAD) - shell::BAR_HEIGHT) / ROW_H) as usize;
        let most = ((sw - 2.0 * (MARGIN + PAD) + GAP) / (COLUMN_W + GAP)) as usize;
        let columns = columns(&sections, rows, most);
        let tallest = columns.iter().map(Vec::len).max().unwrap_or(0);
        let (w, h) =
            (columns.len() as f32 * (COLUMN_W + GAP) - GAP + 2.0 * PAD, tallest as f32 * ROW_H + 2.0 * PAD);
        let top = shell::BAR_HEIGHT;
        let font = crate::draw::text_font(
            &self.scene.style(ROOT),
            &Props::from_iter([("size".to_owned(), json!(TEXT))]),
        );
        let mut ops = vec![
            create(
                SHORTCUTS,
                NodeKind::Group,
                json!({"x": ((sw - w) / 2.0).round(), "y": (top + (sh - top - h) / 2.0).round(), "w": w, "h": h, "_menu": true}),
            ),
            create(
                SHORTCUTS + 1,
                NodeKind::Rect,
                json!({"w": w, "h": h, "color": "$surface", "radius": theme::radius::L, "border_color": "$border", "border_width": 1,
                       "class": "menu-surface"}),
            ),
            insert(SHORTCUTS, SHORTCUTS + 1),
            insert(ROOT, SHORTCUTS),
        ];
        let mut next = SHORTCUTS + 2;
        let mut text = |props: Value| {
            ops.push(create(next, NodeKind::Text, props));
            ops.push(insert(SHORTCUTS, next));
            next += 1;
        };
        for (c, column) in columns.iter().enumerate() {
            let x = PAD + c as f32 * (COLUMN_W + GAP);
            for (r, line) in column.iter().enumerate() {
                let y = PAD + r as f32 * ROW_H + 2.0;
                match line {
                    Line::Heading(t) if t.is_empty() => {}
                    Line::Heading(t) => {
                        text(json!({"x": x, "y": y, "w": COLUMN_W, "h": 18, "text": t, "size": TEXT,
                        "weight": "bold", "color": "$muted", "truncate": true}))
                    }
                    Line::Item { label, keys, enabled } => {
                        let keys_w =
                            keys.as_ref().map_or(0.0, |k| self.layout.text_width(k, &font).ceil() + 2.0);
                        let color = if *enabled { "$text" } else { "$muted" };
                        text(
                            json!({"x": x, "y": y, "w": COLUMN_W - keys_w - 8.0, "h": 18, "text": label, "size": TEXT,
                            "color": color, "truncate": true}),
                        );
                        if let Some(keys) = keys {
                            text(
                                json!({"x": x + COLUMN_W - keys_w, "y": y, "w": keys_w, "h": 18, "text": keys, "size": TEXT,
                                "align": "right", "color": color}),
                            );
                        }
                    }
                }
            }
        }
        self.scene.apply_all(ops);
        self.restack();
        self.fade_in(SHORTCUTS);
    }

    /// Put the sheet away. Whether it was up.
    pub(super) fn hide_shortcuts(&mut self) -> bool {
        let shown = self.shortcuts_shown();
        if shown {
            self.scene.apply(SceneOp::Destroy { id: SHORTCUTS });
        }
        shown
    }

    pub(super) fn shortcuts_shown(&self) -> bool {
        self.scene.node(SHORTCUTS).is_some()
    }

    /// What the sheet lists: the top window's app's own actions, with keys or not,
    /// then every other one that has keys.
    fn shortcut_sections(&self) -> Vec<Vec<Line>> {
        let mut sections = Vec::new();
        let mut shown = Vec::new();
        if let Some(frame) = self.top_window() {
            let own = self.window_actions(frame);
            if !own.is_empty() {
                let mut section = vec![Line::Heading(self.title_of(frame))];
                for a in own {
                    section.push(Line::Item { label: a.label, keys: a.keys, enabled: a.enabled });
                    shown.push(a.action);
                }
                sections.push(section);
            }
        }
        for (kind, heading) in [
            (ActionKind::Edit, "Editing"),
            (ActionKind::Window, "Windows"),
            (ActionKind::Navigation, "Moving Around"),
            (ActionKind::System, "System"),
        ] {
            let mut section = vec![Line::Heading(heading.to_owned())];
            for a in Standard::ALL.iter().filter(|a| a.kind() == kind && !shown.iter().any(|s| s == a.id())) {
                if let Some(keys) = self.keys_of(&(*a).into()) {
                    section.push(Line::Item { label: a.label().to_owned(), keys: Some(keys), enabled: true });
                }
            }
            if section.len() > 1 {
                sections.push(section);
            }
        }
        sections
    }

    fn title_of(&self, frame: NodeId) -> String {
        self.prop(frame, "title").and_then(Value::as_str).unwrap_or("Window").to_owned()
    }

    /// What window `frame`'s app says it does there (or in its open dialog), with
    /// the keys that ask for each where the focus is.
    pub(super) fn window_actions(&self, frame: NodeId) -> Vec<WindowAction> {
        self.actions_in(frame, true)
    }

    /// `window_actions`, with or without those only held, which nothing but a key
    /// can ask for.
    fn actions_in(&self, frame: NodeId, held: bool) -> Vec<WindowAction> {
        let content = || self.apps.content_of(self.apps.window_of(frame)?);
        let Some(node) = self.dialog_in(frame).or_else(content) else { return Vec::new() };
        let all = self.prop(node, ACTIONS).and_then(Value::as_array);
        all.into_iter()
            .flatten()
            .filter_map(|v| AppAction::deserialize(v).ok())
            .filter(|a| held || !a.held)
            .map(|a| WindowAction {
                label: match (&a.label, &a.id) {
                    (Some(label), _) => label.clone(),
                    (None, action) => action.label(),
                },
                keys: self.keys_of(&a.id),
                enabled: a.enabled,
                action: a.id.to_string(),
            })
            .collect()
    }

    /// The window on top but for the assistant's.
    fn window_behind(&self) -> Option<NodeId> {
        let windows = self.scene.top_level().iter().rev().copied();
        windows
            .filter(|&f| wm::is_window(&self.scene, f))
            .find(|&f| !self.apps.is_floating(f) && !self.apps.is_widget(f))
    }

    /// `window_actions`, from the assistant: what the window it's shown over does,
    /// but for what's only held.
    pub(super) fn actions_behind(&self) -> WindowActionsResult {
        let Some(frame) = self.window_behind() else { return WindowActionsResult::default() };
        WindowActionsResult {
            window: self.apps.window_of(frame),
            title: self.title_of(frame),
            actions: self.actions_in(frame, false),
        }
    }

    /// `run_action`, from the assistant: put it away, and have the app do what was
    /// chosen, if it still can.
    pub(super) fn run_action(&mut self, p: &RunActionParams) -> Result<ActionDone, String> {
        let action: Action = p.action.parse()?;
        let frame = self.apps.frame_of(p.window).ok_or_else(|| format!("no window {}", p.window))?;
        if let Some(floating) = self.shown_floating() {
            self.hide_floating(floating);
        }
        self.bring_forward(frame);
        let by = if self.app_action(&action).is_some() { ActionBy::App } else { ActionBy::None };
        Ok(ActionDone { action: p.action.clone(), by, close: None })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn section(name: &str, items: usize) -> Vec<Line> {
        let item = |i| Line::Item { label: format!("{name}{i}"), keys: None, enabled: true };
        std::iter::once(Line::Heading(name.into())).chain((0..items).map(item)).collect()
    }

    fn heights(sections: &[Vec<Line>], rows: usize, most: usize) -> Vec<usize> {
        columns(sections, rows, most).iter().map(Vec::len).collect()
    }

    #[test]
    fn sections_fill_as_few_columns_as_they_fit_in() {
        let s = [section("a", 3), section("b", 3), section("c", 3)];
        assert_eq!(heights(&s, 20, 3), [14], "with a space above all but the first");
        assert_eq!(heights(&s, 10, 3), [9, 4], "none of them split");
        assert_eq!(heights(&s, 4, 3), [4, 4, 4]);
        assert_eq!(heights(&[section("a", 9)], 5, 2), [5, 5], "one too long for a column is");
        assert_eq!(heights(&s, 4, 2), [4, 4], "and the rest is left out");
        assert_eq!(heights(&[], 10, 2), [0]);
    }
}
