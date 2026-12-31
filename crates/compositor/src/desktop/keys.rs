//! The keyboard: a key asks for an action (see `actions`), or is typing for the
//! focused widget or the app.

use protocol::keymap::{ActionKind, ChordKey, Standard};

use super::*;

impl Desktop {
    /// A key pressed: the action the keymap has for it, or else typing.
    pub(super) fn key(&mut self, key: Key, mods: Mods) -> Effect {
        let chord = self.chord(key, mods);
        if self.captured(&chord) {
            return Effect::default();
        }
        // Before anything of an app's has a say.
        if self.escape_full_screen(key) {
            return Effect::default();
        }
        let cancel = self.global_action(&chord) == Some(Standard::Cancel.into());
        // What's half done is cancelled first, and nothing else hears the key.
        if cancel && self.cancel_pending() {
            return Effect::default();
        }
        // Any other key puts the shortcut sheet away, and does what it does.
        if self.global_action(&chord) != Some(Standard::ShowShortcuts.into()) {
            self.hide_shortcuts();
        }
        if self.emoji_key(key, mods) {
            return Effect::default();
        }
        if self.menu.is_some() {
            // An open menu has the keyboard, but for the system's own chords.
            match self.global_action(&chord) {
                Some(a)
                    if matches!(
                        a.kind(),
                        ActionKind::System | ActionKind::Window | ActionKind::Navigation
                    ) =>
                {
                    return self.act(&a).effect;
                }
                _ => self.menu_key(key),
            }
            return Effect::default();
        }
        if let Some(action) = self.action_for(&chord, mods) {
            if self.begin_hold(&action, key, mods) {
                return Effect::default();
            }
            let acted = self.act(&action);
            if acted.by.is_some() {
                return acted.effect;
            }
        }
        self.typed(key, mods);
        Effect::default()
    }

    /// A key that asked for no action, or for one nothing does: typing, for the
    /// focused widget or the app listening for keys.
    pub(super) fn typed(&mut self, key: Key, mods: Mods) {
        let chord = self.chord(key, mods);
        let typing = mods.typing(self.mod_keys);
        // A focused terminal gets every key but Command's.
        if let Some(node) = self.focus.filter(|&n| self.kind(n) == Some(NodeKind::Terminal)) {
            if !typing.command_only {
                self.terminal_key(node, key, mods);
            }
            return;
        }
        // So does a focused surface.
        if !typing.command_only
            && let Some(node) = self.focus.filter(|&n| self.kind(n) == Some(NodeKind::Surface))
        {
            self.surface_key(node, key, mods);
            return;
        }
        let focus = self.focus.filter(|&n| self.scene.node(n).is_some());
        let Some(node) = focus else {
            self.unused_key(None, key, mods);
            return;
        };
        let activate = matches!(key, Key::Enter | Key::Char(' '));
        // What the focused widget does with the key; one that doesn't use it goes
        // on to a key listener (see `key_to_listener`).
        let used = match self.kind(node) {
            // Mod and a letter that isn't text's or a list's own is the app's
            // (Mod+P), wherever the focus is.
            Some(NodeKind::Vlist | NodeKind::TextField | NodeKind::TextArea)
                if chord.mod_key
                    && !chord.sys
                    && !typing.emacs
                    && matches!(chord.key, ChordKey::Char(c) if c.is_ascii_alphabetic() && c != 'a') =>
            {
                false
            }
            Some(NodeKind::Html)
                if key == Key::Escape && mods == Mods::default() && self.html_dismiss(node) =>
            {
                true
            }
            Some(NodeKind::Html | NodeKind::Label | NodeKind::Text) if self.read_key(node, key, typing) => {
                true
            }
            Some(NodeKind::Canvas) => self.canvas_key(node, key, mods),
            // Mod+A is a list's own, whether or not it selects several rows.
            Some(NodeKind::Vlist) => self.list_key(node, key, typing) || chord.mod_key,
            // A one-line field has no lines to move between: plain Up and Down go
            // on to a listener, so a search field can move through its results. (In
            // a number field they step it.)
            Some(NodeKind::TextField)
                if matches!(key, Key::Up | Key::Down)
                    && !mods.alt
                    && !typing.command_only
                    && !self.prop(node, "scrub").is_some_and(Value::is_object) =>
            {
                false
            }
            // Tab is a cell's too, where its app asks for it.
            Some(NodeKind::TextField) if key == Key::Tab => false,
            // Escape types nothing either: a cell being edited can go back to what it
            // was. (A search field was cleared before this, and a dialog cancelled.)
            Some(NodeKind::TextField) if key == Key::Escape => false,
            // Words on a canvas: the object they're in is what's selected again.
            Some(NodeKind::TextArea) if key == Key::Escape && self.leave_words(node) => true,
            Some(NodeKind::TextField | NodeKind::TextArea) => {
                self.text_key(node, key, typing);
                if matches!(key, Key::Char(_) | Key::Backspace) {
                    self.complete_emoji(node);
                }
                true
            }
            Some(NodeKind::Button) if activate => {
                let reply = self.apps.click(node);
                self.send(reply);
                true
            }
            // A container made one control presses as a button; other keys go
            // on to a listener (a month view's arrows).
            Some(NodeKind::Vstack | NodeKind::Hstack | NodeKind::Grid | NodeKind::Group)
                if activate && mods == Mods::default() && self.pressable(node) =>
            {
                let reply = self.apps.click(node);
                self.send(reply);
                true
            }
            // Space on a summary opens or closes its details, as on a button.
            Some(NodeKind::Html) if key == Key::Enter || key == Key::Char(' ') && self.on_button(node) => {
                if let Some(i) = self.prop(node, "_link").and_then(Value::as_u64) {
                    self.follow_link(node, i as usize);
                }
                true
            }
            Some(NodeKind::Checkbox | NodeKind::Toggle) if activate => {
                self.toggle(node);
                true
            }
            Some(NodeKind::Slider) => {
                let p = &self.scene.node(node).expect("exists").props;
                let (min, max, step) =
                    (num(p, "min", 0.0), num(p, "max", 100.0), num(p, "step", 1.0).max(0.001));
                let v = p.get("value").and_then(Value::as_f64).unwrap_or(min as f64) as f32;
                let to = match key {
                    Key::Left | Key::Down => Some(v - step),
                    Key::Right | Key::Up => Some(v + step),
                    Key::PageDown => Some(v - step * 10.0),
                    Key::PageUp => Some(v + step * 10.0),
                    Key::Home => Some(min),
                    Key::End => Some(max),
                    // Any other key goes on to a listener (a player's Space).
                    _ => None,
                };
                if let Some(to) = to {
                    self.set_slider(node, to, min, max, step);
                }
                to.is_some()
            }
            Some(NodeKind::Menu) if matches!(key, Key::Enter | Key::Char(' ')) => {
                if let Some(r) = self.scene.screen_rects().get(&node).map(|r| r.0) {
                    self.open_actions(node, r);
                }
                true
            }
            Some(NodeKind::Select) => match key {
                Key::Enter | Key::Char(' ') => {
                    if let Some(r) = self.scene.screen_rects().get(&node).map(|r| r.0) {
                        self.open_select(node, r);
                    }
                    true
                }
                Key::Up | Key::Down => {
                    let options = self.options(node);
                    let current = self.prop(node, "value").and_then(Value::as_str).map(str::to_owned);
                    let at = current.and_then(|c| options.iter().position(|o| *o == c)).unwrap_or(0);
                    let next = if key == Key::Up {
                        at.saturating_sub(1)
                    } else {
                        (at + 1).min(options.len().saturating_sub(1))
                    };
                    if let Some(v) = options.get(next).cloned() {
                        self.choose_option(node, v);
                    }
                    true
                }
                _ => false,
            },
            _ => false,
        };
        if !used {
            self.unused_key(Some(node), key, mods);
        }
    }

    /// A key the focused widget (`from`) had no use for: the app's own action for
    /// it, a key alone in its `keymap.json` (`Space` for `videos.play-pause`), if it
    /// does that now, or else the app listening for keys.
    fn unused_key(&mut self, from: Option<NodeId>, key: Key, mods: Mods) {
        let chord = self.chord(key, mods);
        if let Some(action) = self.bare_app_action(&chord)
            && (self.begin_hold(&action, key, mods) || self.act(&action).by.is_some())
        {
            return;
        }
        self.key_to_listener(from, key, mods);
    }

    /// Send a key nothing else used to the app listening for keys (`onKey`): the
    /// nearest of `from` and its ancestors that listens, or with nothing focused,
    /// the first listener in the top window. An open dialog keeps the keys to
    /// itself. The event's value is `{key, mods}`, `key` named as the web's
    /// `KeyboardEvent.key` ("ArrowLeft", "Enter", "z").
    pub(super) fn key_to_listener(&mut self, from: Option<NodeId>, key: Key, mods: Mods) {
        let Some(target) = self.listener(from, |d, n| d.apps.listens_for_key(n)) else { return };
        let m = crate::surface::mods(mods);
        let value = json!({
            "key": crate::surface::key_name(key),
            "mods": {"shift": m.shift, "ctrl": m.ctrl, "alt": m.alt, "logo": m.logo},
        });
        let reply = self.apps.event(target, "key", Some(value));
        self.send(reply);
    }

    /// The node an app hears a key or edit from: the nearest of `from` and its
    /// ancestors that `listens`, or with nothing focused, the first in the top
    /// window that does; only in the top window (or its open dialog, which
    /// keeps them from what's behind it), and only a node an app owns.
    pub(super) fn listener(
        &self,
        from: Option<NodeId>,
        listens: impl Fn(&Desktop, NodeId) -> bool,
    ) -> Option<NodeId> {
        let window = self.top_window()?;
        let root = self.dialog_in(window).unwrap_or(window);
        let listens = |n: NodeId| self.apps.owns(n) && listens(self, n);
        let target = match from {
            Some(mut n) => loop {
                if listens(n) {
                    break Some(n);
                }
                if n == root {
                    break None;
                }
                match self.scene.parent(n) {
                    Some(p) => n = p,
                    None => break None,
                }
            },
            None => self.scene.paint_order(root).into_iter().map(|(id, ..)| id).find(|&id| listens(id)),
        }?;
        let mut n = Some(target);
        while let Some(at) = n.filter(|&at| at != root) {
            n = self.scene.parent(at);
        }
        (n == Some(root)).then_some(target)
    }

    /// Cut, copy or paste as a `cut`, `copy` or `paste` event to the app
    /// listening for it: the nearest of `from` and its ancestors that listens, or
    /// with nothing focused, the first listener in the top window, as for keys
    /// (see `key_to_listener`). A copy or cut from a selectable list says which
    /// rows are selected (`{rows: [[first, last], ...]}`); a paste carries what's
    /// on the clipboard (`{text, doc}`), which an app may read this way without
    /// the `clipboard` capability, since the user asked. Returns whether an
    /// app heard it.
    pub(super) fn clip_event(&mut self, from: Option<NodeId>, cmd: EditCmd) -> bool {
        let event = match cmd {
            EditCmd::Cut => "cut",
            EditCmd::Copy => "copy",
            EditCmd::Paste => "paste",
            EditCmd::Undo | EditCmd::Redo | EditCmd::SelectAll | EditCmd::Speak => return false,
        };
        let Some(target) = self.listener(from, |d, n| d.apps.listens_for_clip(n, event)) else {
            return false;
        };
        let value = if event == "paste" {
            // Every form it holds: the app takes the best it understands.
            let mut value = serde_json::to_value(&self.clipboard).expect("serializes");
            value["doc"] = json!(self.clipboard.doc);
            value
        } else {
            let list = from.or(Some(target)).filter(|&f| self.kind(f) == Some(NodeKind::Vlist));
            match list.and_then(|l| self.list_selection(l)) {
                Some((s, ..)) => json!({"rows": selection::ranges_json(&s.ranges)}),
                None => json!({}),
            }
        };
        let reply = self.apps.event(target, event, Some(value));
        self.send(reply);
        true
    }
}
