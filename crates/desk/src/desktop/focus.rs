//! Which widget is where, dialogs, sliders and toggles, and keyboard focus.

use super::*;

impl Desktop {
    /// The interactive widget under (`x`, `y`) in `root`, topmost first.
    /// Inside a transformed group or a canvas, `rect` is where it is before the
    /// transform: see [`Desktop::local`].
    pub(super) fn widget_at(&mut self, root: NodeId, sx: f32, sy: f32) -> Option<(NodeId, NodeKind, Rect)> {
        for (id, rect, clip, xf) in self.scene.paint_order_through(root).into_iter().rev() {
            let (x, y) = untransformed(&xf, sx, sy);
            if !rect.intersect(&clip).contains(x, y) {
                continue;
            }
            let Some(kind) = self.kind(id) else { continue };
            // An object's words are the canvas's to open, not theirs to take a press.
            if kind == NodeKind::TextArea && self.focus != Some(id) && self.words_of(id).is_some() {
                continue;
            }
            match kind {
                NodeKind::Checkbox
                | NodeKind::Toggle
                | NodeKind::Slider
                | NodeKind::Select
                | NodeKind::Menu
                | NodeKind::TextField
                | NodeKind::TextArea
                | NodeKind::Terminal => return Some((id, kind, rect)),
                // A surface that takes no input lets it through to what's under
                // it: a PDF page, so the list of pages scrolls.
                NodeKind::Surface if !self.inert(id) => return Some((id, kind, rect)),
                // An html page takes a mouse's presses, to select its text; a
                // finger's, only on its links, the rest going to what holds it,
                // so it scrolls.
                NodeKind::Html
                    if !self.touch
                        || self.html_link_at(id, rect, x, y).is_some()
                        || self.html_large_at(id, rect, x, y).is_some() =>
                {
                    return Some((id, kind, rect));
                }
                NodeKind::Split => {
                    let p = &self.scene.node(id).expect("exists").props;
                    let at = num(p, "_divider", -1.0);
                    let vertical = p.get("vertical").and_then(Value::as_bool) == Some(true);
                    let (pos, start) = if vertical { (y, rect.y) } else { (x, rect.x) };
                    if at >= 0.0 && pos >= start + at - 2.0 && pos <= start + at + DIVIDER + 2.0 {
                        return Some((id, kind, rect));
                    }
                }
                NodeKind::Scroll | NodeKind::Vlist
                    if self.scroll_extent(id) > 0.0 || self.scroll_x_extent(id) > 0.0 =>
                {
                    return Some((id, kind, rect));
                }
                _ => {}
            }
        }
        None
    }

    /// Screen point (`x`, `y`) in node `id`'s own coordinates: where it lands
    /// before the transforms `id` is drawn through, so it can be compared with
    /// `id`'s rect (a slider in a turned group, a text field on a zoomed canvas).
    pub(super) fn local(&self, id: NodeId, x: f32, y: f32) -> (f32, f32) {
        untransformed(&self.scene.transform_of(id), x, y)
    }

    /// If app window `window` shows a dialog and the focus isn't in it, focus the
    /// dialog's first focusable widget: a dialog takes the window's input.
    pub(super) fn focus_dialog(&mut self, window: u64) {
        let Some(frame) = self.apps.frame_of(window) else { return };
        let Some(d) = self.dialog_in(frame) else { return };
        let inside = |s: &Self, n: NodeId| s.scene.paint_order(d).iter().any(|(id, ..)| *id == n);
        if self.focus.is_some_and(|f| inside(self, f)) {
            return;
        }
        if let Some(&first) = self.focusable(d).first() {
            self.set_focus(Some(first));
        }
    }

    /// The open dialog in window `window`, if any.
    pub(super) fn dialog_in(&self, window: NodeId) -> Option<NodeId> {
        self.scene
            .paint_order(window)
            .into_iter()
            .map(|(id, ..)| id)
            .filter(|&id| self.kind(id) == Some(NodeKind::Dialog))
            .last()
    }

    /// Keep the top bar and overlays above every window.
    pub(super) fn restack(&mut self) {
        // Desktop widgets go under every window, in the order they were in.
        let widgets: Vec<NodeId> = self
            .scene
            .top_level()
            .iter()
            .copied()
            .filter(|&id| wm::is_desktop_widget(&self.scene, id))
            .collect();
        for &id in widgets.iter().rev() {
            self.scene.sink(id);
        }
        // But over the desktop itself and its photo.
        for id in [DESKTOP_PHOTO, DESKTOP] {
            self.scene.sink(id);
        }
        // Windows kept on top go over the others, in the order they were in.
        let on_top: Vec<NodeId> =
            self.scene.top_level().iter().copied().filter(|&id| wm::is_on_top(&self.scene, id)).collect();
        for id in on_top {
            self.scene.raise(id);
        }
        for id in [
            TOP_BAR,
            MENU,
            SUBMENU,
            SWITCHER,
            shortcuts::SHORTCUTS,
            DROP,
            prompt::PROMPT,
            prompt::PROMPT_LIST,
        ] {
            if self.scene.node(id).is_some() {
                self.scene.raise(id);
            }
            // A pie's second ring goes behind its first (`desktop/pie.rs`).
            if id == SUBMENU && self.menu.as_ref().is_some_and(|m| m.pie.is_some()) {
                self.scene.raise(MENU);
            }
        }
    }

    // --- Widgets -----------------------------------------------------------------

    pub(super) fn toggle(&mut self, node: NodeId) {
        let on = self.prop(node, "checked").and_then(Value::as_bool) != Some(true);
        self.set(node, json!({"checked": on}));
        self.event(node, "change", json!(on));
    }

    /// The slider being dragged and its value, before an app's commit.
    pub(super) fn held_slider(&self) -> Option<(NodeId, Value)> {
        match self.drag {
            Some(Drag::Slider(n)) => Some((n, self.prop(n, "value")?.clone())),
            _ => None,
        }
    }

    /// While a slider is dragged the hand wins: put back the value an app's commit
    /// changed. Apps answer each change a moment late (setting the value they last
    /// heard), so their values would drag the knob back behind the pointer. Once
    /// the drag ends, the app's values apply again.
    pub(super) fn keep_slider(&mut self, held: Option<(NodeId, Value)>) {
        if let Some((n, v)) = held
            && self.scene.node(n).is_some()
            && self.prop(n, "value") != Some(&v)
        {
            self.set(n, json!({"value": v}));
        }
    }

    pub(super) fn slide_to(&mut self, node: NodeId, rect: Rect, x: f32) {
        let p = &self.scene.node(node).expect("exists").props;
        let (min, max, step) = (num(p, "min", 0.0), num(p, "max", 100.0), num(p, "step", 1.0));
        let t = ((x - rect.x - 8.0) / (rect.w - 16.0).max(1.0)).clamp(0.0, 1.0);
        self.set_slider(node, min + t * (max - min), min, max, step);
    }

    pub(super) fn set_slider(&mut self, node: NodeId, value: f32, min: f32, max: f32, step: f32) {
        let mut v = value.clamp(min, max);
        if step > 0.0 {
            v = min + ((v - min) / step).round() * step;
        }
        let v = (v.clamp(min, max) * 1000.0).round() / 1000.0;
        if self.prop(node, "value").and_then(Value::as_f64) != Some(v as f64) {
            self.set(node, json!({"value": v}));
            self.event(node, "change", json!(v));
        }
    }

    pub(super) fn set_focus(&mut self, node: Option<NodeId>) {
        if node == self.focus {
            return;
        }
        if let Some(old) = self.focus.take()
            && self.scene.node(old).is_some()
        {
            self.set(old, json!({"_focus": false, "_sel": Value::Null}));
            if let Some(view) = self.terms.get_mut(&old) {
                view.sel = None;
            }
            self.read_sels.remove(&old);
            self.tell_selection(old);
            // Its keys come up somewhere else now.
            self.release_surface_keys(|n, _| n == old);
            self.surface_input(old, protocol::surface::SurfaceInput::Focus { on: false });
        }
        self.focus = node;
        if let Some(n) = node {
            self.set(n, json!({"_focus": true}));
            self.surface_input(n, protocol::surface::SurfaceInput::Focus { on: true });
            if matches!(self.kind(n), Some(NodeKind::TextField | NodeKind::TextArea)) {
                self.leave_things(n);
                self.enter_words(n);
                self.edit(n, |_| None);
            }
            // Its own keys: nothing on it is typed in now.
            if self.edits(n).is_some() {
                self.tell_typing(n, None);
            }
        }
    }

    /// Widgets in `root` that take keyboard focus, in order.
    pub(super) fn focusable(&self, root: NodeId) -> Vec<NodeId> {
        self.scene
            .paint_order(root)
            .into_iter()
            .map(|(id, ..)| id)
            .filter(|&id| {
                self.apps.owns(id)
                    && self.words_of(id).is_none()
                    && (self.selectable(id).is_some()
                        || self.scroll_keys(id)
                        || (self.apps.listens_for_key(id)
                            && self.prop(id, "focusable") == Some(&Value::Bool(true)))
                        || self.pressable(id)
                        || (self.edits(id).is_some()
                            && (self.scene.on_document(id).is_none() || self.scene.holds_objects(id)))
                        || (self.kind(id) == Some(NodeKind::Surface) && !self.inert(id))
                        || (self.kind(id) == Some(NodeKind::Html) && self.html_links(id) > 0)
                        || matches!(
                            self.kind(id),
                            Some(
                                NodeKind::Button
                                    | NodeKind::Checkbox
                                    | NodeKind::Toggle
                                    | NodeKind::Slider
                                    | NodeKind::Select
                                    | NodeKind::Menu
                                    | NodeKind::TextField
                                    | NodeKind::TextArea
                                    | NodeKind::Terminal
                            )
                        ))
            })
            .collect()
    }

    /// Whether `id` is a container made one control (`onClick` and
    /// `focusable: true` on a stack, the SDK's `pressable`): a Tab stop that
    /// Enter and Space press, as a button.
    pub(super) fn pressable(&self, id: NodeId) -> bool {
        matches!(self.kind(id), Some(NodeKind::Vstack | NodeKind::Hstack | NodeKind::Grid | NodeKind::Group))
            && self.prop(id, "focusable") == Some(&Value::Bool(true))
            && self.apps.listens_for_click(id)
    }

    /// Whether `id` is a surface that takes no input (`input: false`).
    pub(super) fn inert(&self, id: NodeId) -> bool {
        self.kind(id) == Some(NodeKind::Surface) && self.prop(id, "input") == Some(&Value::Bool(false))
    }

    /// Whether `id` is a list without a selection that the keyboard scrolls
    /// (`scroll_keys: true`), as a document's pages are.
    pub(super) fn scroll_keys(&self, id: NodeId) -> bool {
        self.kind(id) == Some(NodeKind::Vlist)
            && self.selectable(id).is_none()
            && self.prop(id, "scroll_keys") == Some(&Value::Bool(true))
    }

    /// The topmost visible window: an app's, not a desktop widget or one kept on
    /// top (a magnifier), which never have the keyboard (nor the keys that close,
    /// move or minimize the top window).
    pub(super) fn top_window(&self) -> Option<NodeId> {
        self.scene
            .top_level()
            .iter()
            .rev()
            .copied()
            .find(|&id| wm::is_window(&self.scene, id) && wm::takes_turns(&self.scene, id))
    }

    pub(super) fn move_focus(&mut self, back: bool) {
        let Some(window) = self.top_window() else { return };
        let root = self.dialog_in(window).unwrap_or(window);
        // A page's links take Tab first.
        if let Some(f) = self.focus.filter(|&f| self.kind(f) == Some(NodeKind::Html))
            && self.tab_in_html(f, back)
        {
            return;
        }
        // And a canvas's objects.
        if let Some(f) = self.focus.filter(|&f| self.edits(f).is_some())
            && self.tab_on_canvas(f, back)
        {
            return;
        }
        let order = self.focusable(root);
        if order.is_empty() {
            return;
        }
        let at = self.focus.and_then(|f| order.iter().position(|&n| n == f));
        let next = match (at, back) {
            (None, false) => 0,
            (None, true) => order.len() - 1,
            (Some(i), false) => (i + 1) % order.len(),
            (Some(i), true) => (i + order.len() - 1) % order.len(),
        };
        self.set_focus(Some(order[next]));
        // Into a page, onto its first link (its last, going back).
        let n = order[next];
        if self.kind(n) == Some(NodeKind::Html) {
            let count = self.html_links(n);
            self.focus_link(n, if back { count - 1 } else { 0 });
        } else if self.edits(n).is_some() {
            // Onto a canvas's first object, unless some are selected.
            if self.scene.selected_objects(n).is_empty() || at.is_some_and(|i| order[i] == n) {
                self.set(n, json!({"_selected": []}));
                self.tab_on_canvas(n, back);
            }
        } else {
            self.show_focused(n);
        }
    }

    /// Scroll what `node` is in so it can be seen, if it can't be: the keyboard
    /// moved the focus there.
    fn show_focused(&mut self, node: NodeId) {
        if let Some(&(r, _)) = self.scene.screen_rects().get(&node) {
            self.reveal_in_scroll(node, 0.0, r.h, false);
        }
    }

    /// Move the focus to the first widget in the next part of the window (a pane
    /// of a split view), or the one before. False if it has just one.
    pub(super) fn move_group(&mut self, back: bool) -> bool {
        let Some(window) = self.top_window() else { return false };
        let root = self.dialog_in(window).unwrap_or(window);
        // Each pane with something to focus, in order, and its first such widget.
        let mut panes: Vec<(Option<NodeId>, NodeId)> = Vec::new();
        for n in self.focusable(root) {
            let pane = self.pane_of(n, root);
            if panes.iter().all(|(p, _)| *p != pane) {
                panes.push((pane, n));
            }
        }
        if panes.len() < 2 {
            return false;
        }
        let here = self.focus.map(|f| self.pane_of(f, root));
        let at = here.and_then(|h| panes.iter().position(|(p, _)| *p == h));
        let next = match (at, back) {
            (None, false) => 0,
            (None, true) => panes.len() - 1,
            (Some(i), false) => (i + 1) % panes.len(),
            (Some(i), true) => (i + panes.len() - 1) % panes.len(),
        };
        self.set_focus(Some(panes[next].1));
        self.show_focused(panes[next].1);
        true
    }

    /// The pane of the innermost split view in `root` that `node` is in.
    fn pane_of(&self, mut node: NodeId, root: NodeId) -> Option<NodeId> {
        while node != root {
            let parent = self.scene.parent(node)?;
            if self.kind(parent) == Some(NodeKind::Split) {
                return Some(node);
            }
            node = parent;
        }
        None
    }

    /// Scroll what the focus is in, or else what's under the pointer, by most of
    /// its height. False if nothing there scrolls.
    pub(super) fn scroll_page(&mut self, up: bool) -> bool {
        // From the focus out, then whatever is under the pointer, topmost first.
        let mut tries = Vec::new();
        let mut at = self.focus.filter(|&f| self.scene.node(f).is_some());
        while let Some(n) = at {
            tries.push(n);
            at = self.scene.parent(n);
        }
        let (x, y) = self.seat.cursor();
        if let Some(window) = self.wm.window_at(&self.scene, x, y) {
            let root = self.dialog_in(window).unwrap_or(window);
            let under = self.scene.paint_order(root).into_iter().rev();
            tries
                .extend(under.filter(|(_, r, clip, ..)| r.intersect(clip).contains(x, y)).map(|(id, ..)| id));
        }
        let Some(view) = tries.into_iter().find(|&id| {
            matches!(self.kind(id), Some(NodeKind::Scroll | NodeKind::Vlist | NodeKind::TextArea))
                && self.scroll_extent(id) > 0.0
        }) else {
            return false;
        };
        let height = self.scene.screen_rects().get(&view).map_or(0.0, |r| r.0.h);
        self.scroll_by(view, if up { -0.9 } else { 0.9 } * height);
        true
    }

    // --- Text --------------------------------------------------------------------
}

/// Screen point (`x`, `y`) mapped back through `xf`: where it lands untransformed.
pub(super) fn untransformed(xf: &crate::transform::Affine, x: f32, y: f32) -> (f32, f32) {
    if xf.is_identity() {
        return (x, y);
    }
    xf.inverse().map_or((f32::NAN, f32::NAN), |i| i.apply(x, y))
}
