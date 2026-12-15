//! The keyboard: shortcuts, and where each key goes.

use super::*;

impl Desktop {
    pub(super) fn key(&mut self, key: Key, mods: Mods) -> Effect {
        // Escape stops picking for the inspector, and nothing else hears it.
        if key == Key::Escape && self.picking.is_some() {
            self.end_pick(None, true);
            return Effect::default();
        }
        // Escape drops a dragged row back where it was, and nothing else hears it.
        if key == Key::Escape && matches!(self.drag, Some(Drag::Reorder(_))) {
            self.cancel_reorder();
            return Effect::default();
        }
        // So do dragged nodes: they slide back.
        if key == Key::Escape && matches!(&self.drag, Some(Drag::Nodes(d)) if d.active()) {
            self.cancel_node_drag();
            return Effect::default();
        }
        // What's tracked is let go, and its app puts back what it changed.
        if key == Key::Escape
            && let Some(&Drag::Track { node, .. }) = self.drag.as_ref()
        {
            self.track(node, "cancel", None);
            self.drag = None;
            return Effect::default();
        }
        // And a dragged number: it's what it was.
        if key == Key::Escape && matches!(&self.drag, Some(Drag::Scrub(s)) if s.active) {
            if let Some(Drag::Scrub(s)) = self.drag.take() {
                self.scrub_to(s.node, &s.text);
            }
            return Effect::default();
        }
        // Shortcuts the compositor keeps for itself.
        // The launch key: Command-Space, or Ctrl-Alt-Space on a host (a Mac) that
        // keeps Command-Space for itself.
        if key == Key::Char(' ')
            && ((mods.logo && !mods.ctrl && !mods.alt) || (mods.ctrl && mods.alt && !mods.logo))
        {
            self.launch_key();
            return Effect::default();
        }
        if key == Key::Escape
            && self.menu.is_none()
            && let Some(frame) = self.shown_floating()
        {
            self.hide_floating(frame);
            return Effect::default();
        }
        if key == Key::Tab && (mods.alt || mods.logo) {
            let effect =
                self.seat.handle(Input::Shortcut(Shortcut::NextWindow), &mut self.scene, &mut self.wm);
            if let Some(raised) = effect.raised.filter(|&r| self.wm.is_minimized(r)) {
                self.restore(raised);
            }
            self.restack();
            self.show_switcher(effect.raised);
            return effect;
        }
        if mods.ctrl && mods.alt {
            // The inspector's overlay. A Mac's Option turns the letter into another
            // character (ø, π), so those count too.
            let toggle = |on: bool| Some(!on);
            let s = self.inspector.state;
            let p = match key {
                Key::Char('i' | 'I' | 'ˆ') => Some(protocol::scene::InspectOverlayParams {
                    hover: toggle(s.hover),
                    ..Default::default()
                }),
                Key::Char('o' | 'O' | 'ø' | 'Ø') => Some(protocol::scene::InspectOverlayParams {
                    outlines: toggle(s.outlines),
                    ..Default::default()
                }),
                Key::Char('p' | 'P' | 'π' | '∏') => Some(protocol::scene::InspectOverlayParams {
                    flash: toggle(s.flash),
                    ..Default::default()
                }),
                _ => None,
            };
            if let Some(p) = p {
                self.set_inspector(p);
                return Effect::default();
            }
            match key {
                Key::Left => {
                    self.switch_workspace(if self.workspace > 1 { self.workspace - 1 } else { WORKSPACES })
                }
                Key::Right => self.switch_workspace(self.workspace % WORKSPACES + 1),
                Key::Up => self.maximize_top(),
                Key::Down => self.minimize_top(),
                Key::Char(c) => {
                    // Shift changes what the digit types ("!" on many layouts), so
                    // also accept the shifted symbols of a US layout.
                    let n = match c {
                        '1'..='9' => c as u32 - '0' as u32,
                        '!' => 1,
                        '@' => 2,
                        '#' => 3,
                        '$' => 4,
                        _ => 0,
                    };
                    if (1..=WORKSPACES).contains(&n) {
                        if mods.shift { self.move_top_window(n) } else { self.switch_workspace(n) }
                    }
                }
                _ => {}
            }
            return Effect::default();
        }
        // Command-Up maximizes, except in a text area, which takes it as the
        // start of its text (Ctrl-Alt-Up maximizes from anywhere).
        let in_text_area = self.focus.is_some_and(|f| self.kind(f) == Some(NodeKind::TextArea));
        if mods.logo && key == Key::Up && !in_text_area {
            self.maximize_top();
            return Effect::default();
        }
        // Command-M minimizes, as on a Mac (Ctrl-Alt-Down too).
        if mods.logo && !mods.ctrl && matches!(key, Key::Char('m' | 'M')) {
            self.minimize_top();
            return Effect::default();
        }
        if self.menu.is_some() {
            self.menu_key(key);
            return Effect::default();
        }
        // A focused terminal gets every other key, Tab and Escape included.
        if let Some(node) = self.focus.filter(|&n| self.kind(n) == Some(NodeKind::Terminal)) {
            self.terminal_key(node, key, mods);
            return Effect::default();
        }
        // A web page's Command (or Ctrl) with C, X, V or A: an Edit command, the
        // same on every platform, carrying the clipboard to a paste.
        if let Some(node) =
            self.focus.filter(|&n| self.kind(n) == Some(NodeKind::Surface) && self.web_surface(n))
            && !mods.shift
            && !mods.alt
            && mods.ctrl != mods.logo
            && let Some(action) = surface_edit_action(key)
        {
            self.surface_edit(node, action);
            return Effect::default();
        }
        // So does a focused surface, but Command shortcuts stay the system's.
        if !mods.logo
            && let Some(node) = self.focus.filter(|&n| self.kind(n) == Some(NodeKind::Surface))
        {
            self.surface_key(node, key, mods);
            return Effect::default();
        }
        if key == Key::Escape
            && let Some(window) = self.top_window()
            && let Some(d) = self.dialog_in(window)
        {
            let reply = self.apps.event(d, "cancel", None);
            self.send(reply);
            return Effect::default();
        }
        if key == Key::Tab {
            self.move_focus(mods.shift);
            return Effect::default();
        }
        let focus = self.focus.filter(|&n| self.scene.node(n).is_some());
        // Cut, copy and paste where the focus isn't text go to the app that
        // listens for them, if one does. Text fields, text areas and read-only
        // text with something selected copy their own selection.
        let in_text = focus.is_some_and(|n| {
            matches!(self.kind(n), Some(NodeKind::TextField | NodeKind::TextArea))
                || self.has_read_selection(n)
        });
        if !in_text && self.clip_key(focus, key, mods) {
            return Effect::default();
        }
        let Some(node) = focus else {
            self.key_to_listener(None, key, mods);
            return Effect::default();
        };
        let activate = matches!(key, Key::Enter | Key::Char(' '));
        // What the focused widget does with the key; one that doesn't use it goes
        // on to a key listener (see `key_to_listener`).
        let used = match self.kind(node) {
            // Command and a letter that isn't text's or a list's own is the app's
            // (Command-P), wherever the focus is.
            Some(NodeKind::Vlist | NodeKind::TextField | NodeKind::TextArea) if app_command(key, mods) => {
                false
            }
            Some(NodeKind::Html | NodeKind::Label | NodeKind::Text) if self.read_key(node, key, mods) => true,
            Some(NodeKind::Vlist) => {
                self.list_key(node, key, mods);
                true
            }
            // A one-line field has no lines to move between: plain Up and Down go
            // on to a listener, so a search field can move through its results. (In
            // a number field they step it.)
            Some(NodeKind::TextField)
                if matches!(key, Key::Up | Key::Down)
                    && !mods.alt
                    && !mods.logo
                    && !self.prop(node, "scrub").is_some_and(Value::is_object) =>
            {
                false
            }
            Some(NodeKind::TextField | NodeKind::TextArea) => {
                self.text_key(node, key, mods);
                true
            }
            Some(NodeKind::Button) if activate => {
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
            self.key_to_listener(Some(node), key, mods);
        }
        Effect::default()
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

    /// Command or Ctrl with X, C or V (and not Shift or Alt, or Ctrl with
    /// Command), as a `cut`, `copy` or `paste` event to the app listening for
    /// it: the nearest of `from` and its ancestors that listens, or with
    /// nothing focused, the first listener in the top window, as for keys (see
    /// `key_to_listener`). A copy or cut from a selectable list says which rows
    /// are selected (`{rows: [[first, last], ...]}`); a paste carries what's on
    /// the clipboard (`{text, doc}`), which an app may read this way without
    /// the `clipboard` capability, since the user asked. Returns whether an
    /// app heard it.
    pub(super) fn clip_key(&mut self, from: Option<NodeId>, key: Key, mods: Mods) -> bool {
        if mods.shift || mods.alt || mods.ctrl == mods.logo {
            return false;
        }
        let event = match key {
            Key::Char('x' | 'X') => "cut",
            Key::Char('c' | 'C') => "copy",
            Key::Char('v' | 'V') => "paste",
            _ => return false,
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

    // --- Menus -------------------------------------------------------------------
}

/// The Edit command a shortcut's letter asks a surface for.
fn surface_edit_action(key: Key) -> Option<protocol::surface::EditAction> {
    use protocol::surface::EditAction;
    match key {
        Key::Char('c' | 'C') => Some(EditAction::Copy),
        Key::Char('x' | 'X') => Some(EditAction::Cut),
        Key::Char('v' | 'V') => Some(EditAction::Paste),
        Key::Char('a' | 'A') => Some(EditAction::SelectAll),
        _ => None,
    }
}

/// Whether a key is Command and a letter other than those of the Edit menu.
fn app_command(key: Key, mods: Mods) -> bool {
    mods.logo
        && !mods.ctrl
        && matches!(key, Key::Char(c) if c.is_ascii_alphabetic() && !"acvxz".contains(c.to_ascii_lowercase()))
}
