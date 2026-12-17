//! The Edit menu every app window has: Undo, Redo, Cut, Copy, Paste and Select
//! All, under the app menu, and on a secondary click on text (a text field or
//! area, a terminal, or read-only text). Each item is an action (see `actions`)
//! done where the focus is, so the menu and the keyboard can't disagree: the
//! compositor's own editing in a text widget, a terminal's copy and paste, a
//! read-only selection's copy, or else the app's `cut`, `copy` and `paste`
//! events (and its `onKey` for Undo, Redo and Select All). Items that couldn't
//! act now are dimmed.

use protocol::keymap::Standard;

use super::actions::By;
use super::*;

/// A command of the Edit menu, named as #117's standard vocabulary names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EditCmd {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
}

/// A menu item that can't act now: drawn dimmed, and choosing it does nothing.
/// Other items' values are app items' labels, so it starts with a character
/// none of those can.
pub(super) const DISABLED_ITEM: &str = "\u{0}off";

impl EditCmd {
    pub(super) const ALL: [EditCmd; 6] =
        [EditCmd::Undo, EditCmd::Redo, EditCmd::Cut, EditCmd::Copy, EditCmd::Paste, EditCmd::SelectAll];

    /// Its standard command name.
    pub(super) fn name(self) -> &'static str {
        match self {
            EditCmd::Undo => "edit.undo",
            EditCmd::Redo => "edit.redo",
            EditCmd::Cut => "edit.cut",
            EditCmd::Copy => "edit.copy",
            EditCmd::Paste => "edit.paste",
            EditCmd::SelectAll => "edit.select_all",
        }
    }

    fn label(self) -> &'static str {
        match self {
            EditCmd::Undo => "Undo",
            EditCmd::Redo => "Redo",
            EditCmd::Cut => "Cut",
            EditCmd::Copy => "Copy",
            EditCmd::Paste => "Paste",
            EditCmd::SelectAll => "Select All",
        }
    }

    /// Its value in a menu: its name, after a character no app item's label
    /// starts with.
    pub(super) fn value(self) -> String {
        format!("\u{0}{}", self.name())
    }

    pub(super) fn of_value(value: &str) -> Option<EditCmd> {
        Self::ALL.into_iter().find(|c| value.strip_prefix('\u{0}') == Some(c.name()))
    }

    /// The command that `action` is, if it's one.
    pub(super) fn of(action: Standard) -> Option<EditCmd> {
        Some(match action {
            Standard::Undo => EditCmd::Undo,
            Standard::Redo => EditCmd::Redo,
            Standard::Cut => EditCmd::Cut,
            Standard::Copy => EditCmd::Copy,
            Standard::Paste => EditCmd::Paste,
            Standard::SelectAll => EditCmd::SelectAll,
            _ => return None,
        })
    }

    /// The key an app's `onKey` hears for it, if nothing else does it.
    fn key(self) -> (Key, Mods) {
        let key = match self {
            EditCmd::Undo | EditCmd::Redo => 'z',
            EditCmd::Cut => 'x',
            EditCmd::Copy => 'c',
            EditCmd::Paste => 'v',
            EditCmd::SelectAll => 'a',
        };
        (Key::Char(key), Mods { logo: true, shift: self == EditCmd::Redo, ..Mods::default() })
    }
}

impl Desktop {
    /// Do `cmd` where the focus is, from a menu: as its keys do.
    pub(super) fn edit_command(&mut self, cmd: EditCmd) {
        if self.edit_action(cmd).is_none() {
            let (key, mods) = cmd.key();
            self.typed(key, mods);
        }
    }

    /// Do `cmd` where the focus is: in the focused widget if it can, or else in
    /// the app. Returns who did it, None if nothing does.
    pub(super) fn edit_action(&mut self, cmd: EditCmd) -> Option<By> {
        use protocol::surface::EditAction;
        let focus = self.focus.filter(|&n| self.scene.node(n).is_some());
        if let Some(node) = focus {
            match self.kind(node) {
                Some(NodeKind::TextField | NodeKind::TextArea) => {
                    self.text_edit(node, cmd);
                    return Some(By::Widget);
                }
                Some(NodeKind::Terminal) => return self.terminal_edit(node, cmd).then_some(By::Widget),
                Some(NodeKind::Surface) if self.web_surface(node) => {
                    let action = match cmd {
                        EditCmd::Copy => EditAction::Copy,
                        EditCmd::Cut => EditAction::Cut,
                        EditCmd::Paste => EditAction::Paste,
                        EditCmd::SelectAll => EditAction::SelectAll,
                        EditCmd::Undo | EditCmd::Redo => return None,
                    };
                    self.surface_edit(node, action);
                    return Some(By::Widget);
                }
                _ if cmd == EditCmd::Copy && self.has_read_selection(node) => {
                    self.copy_read(node);
                    return Some(By::Widget);
                }
                Some(NodeKind::Html | NodeKind::Label | NodeKind::Text) if cmd == EditCmd::SelectAll => {
                    self.select_all_read(node);
                    return Some(By::Widget);
                }
                Some(NodeKind::Vlist) if cmd == EditCmd::SelectAll && self.select_all_rows(node) => {
                    return Some(By::Widget);
                }
                _ => {}
            }
        }
        self.clip_event(focus, cmd).then_some(By::App)
    }

    /// Whether `cmd` would do something where the focus is now.
    pub(super) fn edit_enabled(&self, cmd: EditCmd) -> bool {
        use EditCmd::*;
        let focus = self.focus.filter(|&n| self.scene.node(n).is_some());
        let pasting = !self.clipboard.text.is_empty();
        let picture = self.clipboard.image.is_some();
        match focus.and_then(|n| self.kind(n)) {
            Some(NodeKind::TextField | NodeKind::TextArea) => {
                let node = focus.expect("a kind");
                let secret = self.prop(node, "secret").and_then(Value::as_bool) == Some(true);
                let selected = self.edits.get(&node).is_some_and(|e| e.selection().is_some());
                let history = self.histories.get(&node);
                match cmd {
                    Undo => history.is_some_and(TextHistory::can_undo),
                    Redo => history.is_some_and(TextHistory::can_redo),
                    Cut | Copy => selected && !secret,
                    // A picture, if the app takes it here.
                    Paste => pasting || (picture && self.app_edit_enabled(focus, cmd, true)),
                    SelectAll => true,
                }
            }
            Some(NodeKind::Terminal) => {
                let selected =
                    focus.and_then(|n| self.terms.get(&n)).is_some_and(|v| v.selection().is_some());
                match cmd {
                    Copy => selected,
                    Paste => pasting,
                    SelectAll => true,
                    Undo | Redo | Cut => false,
                }
            }
            Some(NodeKind::Html | NodeKind::Label | NodeKind::Text) if self.reads(focus.expect("a kind")) => {
                match cmd {
                    Copy => self.has_read_selection(focus.expect("a kind")),
                    SelectAll => true,
                    // The app may take the others from the page or label.
                    Cut | Paste | Undo | Redo => self.app_edit_enabled(focus, cmd, pasting),
                }
            }
            // A web page: its selection is the page's own, so Copy and Cut
            // are offered whatever it is (and do nothing with none).
            Some(NodeKind::Surface) if self.web_surface(focus.expect("a kind")) => match cmd {
                Cut | Copy | SelectAll => true,
                Paste => pasting,
                Undo | Redo => false,
            },
            Some(NodeKind::Vlist) if cmd == SelectAll => {
                let multiple = focus
                    .and_then(|n| self.list_selection(n))
                    .is_some_and(|(_, _, m)| m == selection::Mode::Multiple);
                multiple || self.app_edit_enabled(focus, cmd, pasting)
            }
            _ => self.app_edit_enabled(focus, cmd, pasting),
        }
    }

    /// Whether the app hears `cmd` from `focus` (see `clip_event` and
    /// `key_to_listener`): Cut, Copy and Paste if it listens for them (and for
    /// a paste, something's on the clipboard), the rest if it listens for keys.
    fn app_edit_enabled(&self, focus: Option<NodeId>, cmd: EditCmd, pasting: bool) -> bool {
        let event = match cmd {
            EditCmd::Cut => "cut",
            EditCmd::Copy => "copy",
            EditCmd::Paste if !pasting && self.clipboard.image.is_none() => return false,
            EditCmd::Paste => "paste",
            EditCmd::Undo | EditCmd::Redo | EditCmd::SelectAll => {
                return self.listener(focus, |d, n| d.apps.listens_for_key(n)).is_some();
            }
        };
        self.listener(focus, |d, n| d.apps.listens_for_clip(n, event)).is_some()
    }

    /// Menu items (labels and values) for `cmds`, those that can't act now
    /// dimmed.
    pub(super) fn edit_items(&self, cmds: &[EditCmd]) -> (Vec<String>, Vec<String>) {
        cmds.iter()
            .map(|&c| {
                let value = if self.edit_enabled(c) { c.value() } else { DISABLED_ITEM.to_owned() };
                (c.label().to_owned(), value)
            })
            .unzip()
    }

    /// The Edit commands a secondary click on `node` offers, if it's text: all
    /// but Undo and Redo in a text field or area, Copy, Paste and Select All in
    /// a terminal, and Copy and Select All in read-only text.
    pub(super) fn text_edit_cmds(&self, node: NodeId) -> Option<&'static [EditCmd]> {
        use EditCmd::*;
        match self.kind(node)? {
            NodeKind::TextField | NodeKind::TextArea => Some(&[Cut, Copy, Paste, SelectAll]),
            NodeKind::Terminal => Some(&[Copy, Paste, SelectAll]),
            NodeKind::Surface if self.web_surface(node) => Some(&[Cut, Copy, Paste, SelectAll]),
            NodeKind::Html | NodeKind::Label | NodeKind::Text if self.reads(node) => Some(&[Copy, SelectAll]),
            _ => None,
        }
    }
}
