//! Workspaces, minimizing and restoring windows, media keys and the window switcher.

use super::*;

impl Desktop {
    /// Ask db for the installed apps, to show the Apps menu under the Apps button
    /// (`at` none) or at a point.
    pub(super) fn list_apps(&mut self, at: Option<(f32, f32)>) {
        self.request(Some(Pending::Launcher { at }), "db", "query", json!({"type": "App", "limit": 100}));
    }

    // --- Workspaces and windows ----------------------------------------------------

    /// Show workspace `n`: its windows appear and the others' hide.
    pub fn switch_workspace(&mut self, n: u32) {
        let from = self.workspace;
        self.workspace = n.clamp(1, WORKSPACES);
        self.apps.workspace = self.workspace;
        self.wm.workspace = self.workspace;
        let frames: Vec<NodeId> = self
            .scene
            .top_level()
            .iter()
            .copied()
            .filter(|&id| self.prop(id, "window").and_then(Value::as_bool) == Some(true))
            .collect();
        for id in frames {
            let ws = self.prop(id, "workspace").and_then(Value::as_u64).unwrap_or(1) as u32;
            // Minimized windows stay hidden on every workspace; desktop widgets
            // show on all of them.
            let widget = wm::is_desktop_widget(&self.scene, id);
            let hidden = (ws != self.workspace && !widget) || self.wm.is_minimized(id);
            if self.prop(id, "hidden").and_then(Value::as_bool).unwrap_or(false) != hidden {
                self.set(id, json!({"hidden": hidden}));
                // The windows that appear slide in from the side being moved to.
                if !hidden && from != self.workspace {
                    let x = self.prop(id, "x").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                    let dx = if self.workspace > from { SLIDE } else { -SLIDE };
                    self.scene.animate_from(
                        id,
                        "x",
                        crate::anim::Val::Num(x + dx),
                        MOVE,
                        crate::anim::Ease::Out,
                    );
                }
            }
        }
        if self.focus.is_some_and(|f| self.top_window().is_none_or(|w| !self.scene.is_within(f, w))) {
            self.set_focus(None);
        }
        shell::set_workspace(&mut self.scene, self.workspace);
        self.show_minimized();
        log::info!("wm: workspace {}", self.workspace);
    }

    // --- Window animations -------------------------------------------------------------

    /// Show new window `frame`, held back until now, fading and growing in.
    pub(super) fn reveal(&mut self, frame: NodeId) {
        self.revealing.remove(&frame);
        if self.scene.reveal(frame) {
            let a = crate::winanim::open(self.scene.reduce_motion());
            self.scene.animate_window(frame, a);
        }
        // The assistant, shown as it opened, is typed into at once.
        if self.apps.is_floating(frame) && !self.wm.is_minimized(frame) {
            self.focus_first_field(frame);
        }
    }

    /// Minimize window `frame`: it leaves the screen, input and the focus order at
    /// once, its ghost shrinks into its new entry in the top bar, and its app hears
    /// it's hidden.
    pub(super) fn minimize(&mut self, frame: NodeId) {
        if self.scene.is_held(frame) {
            self.reveal(frame);
        }
        let ghost = self.scene.ghost(frame);
        if !self.wm.minimize(&mut self.scene, frame) {
            self.scene.drop_ghost(frame);
            return;
        }
        log::info!("wm: minimized window {frame}");
        self.spill_snow_cap(frame);
        self.show_minimized();
        if ghost {
            let entry = shell::minimized_rect(&self.scene, frame);
            let a = crate::winanim::minimize(self.scene.reduce_motion(), self.minimize_effect, entry);
            self.scene.animate_window(frame, a);
        }
        if self.focus.is_some_and(|f| self.scene.is_within(f, frame)) {
            self.set_focus(None);
        }
        if self.pressed_title.is_some_and(|w| self.apps.frame_of(w) == Some(frame)) {
            self.pressed_title = None;
        }
        self.mark_active();
        if let Some(w) = self.apps.window_of(frame) {
            let reply = self.apps.visibility(w, false);
            self.send(reply);
        }
    }

    /// Minimize the topmost window.
    pub(super) fn minimize_top(&mut self) {
        if let Some(frame) = self.top_window() {
            self.minimize(frame);
        }
    }

    /// Restore minimized window `frame` (switching to its workspace), growing it
    /// back out of its entry in the top bar.
    pub(super) fn restore(&mut self, frame: NodeId) {
        if !self.wm.is_minimized(frame) {
            return;
        }
        let entry = shell::minimized_rect(&self.scene, frame);
        let ws = self.prop(frame, "workspace").and_then(Value::as_u64).unwrap_or(1) as u32;
        if ws != self.workspace {
            self.switch_workspace(ws);
        }
        self.wm.restore(&mut self.scene, frame);
        log::info!("wm: restored window {frame}");
        self.scene.drop_ghost(frame);
        self.restack();
        self.show_minimized();
        let a = crate::winanim::restore(self.scene.reduce_motion(), self.minimize_effect, entry);
        self.scene.animate_window(frame, a);
        self.mark_active();
        if let Some(w) = self.apps.window_of(frame) {
            let reply = self.apps.visibility(w, true);
            self.send(reply);
        }
    }

    /// Bring the top bar's entries up to date with the windows minimized on this
    /// workspace.
    pub(super) fn show_minimized(&mut self) {
        let entries: Vec<(NodeId, String)> = self
            .wm
            .minimized()
            .iter()
            .copied()
            .filter(|&f| self.wm.restorable(&self.scene, f))
            .map(|f| (f, self.prop(f, "title").and_then(Value::as_str).unwrap_or("Window").to_owned()))
            .collect();
        shell::set_minimized(&mut self.scene, self.seat.bounds().0, &entries);
    }

    /// A media key: ask audiod for what it means.
    pub(super) fn media_key(&mut self, key: crate::input::MediaKey) {
        use crate::input::MediaKey::{BrightnessDown, BrightnessUp};
        if matches!(key, BrightnessUp | BrightnessDown) {
            return self.step_brightness(key == BrightnessUp);
        }
        match media::request_for_key(key, self.audio.as_deref(), &mut self.muted_from) {
            Some((method, params)) => {
                log::info!("media: {key:?} key: {method}");
                self.request(None, protocol::audio::SERVICE, method, params);
            }
            None => log::info!("media: {key:?} key, but audiod hasn't said what's playing"),
        }
    }

    /// Show app `app`: its window if it has one (on its workspace, raised), or
    /// else start it. (session's `launch` would restart a running app.)
    pub(super) fn open_app(&mut self, app: &str) {
        let Some(frame) = self.apps.frame_of_app(app) else {
            self.request(None, "session", "launch", json!({"app": app}));
            return;
        };
        if self.wm.is_minimized(frame) {
            return self.restore(frame);
        }
        let ws = self.prop(frame, "workspace").and_then(Value::as_u64).unwrap_or(1) as u32;
        if ws != self.workspace {
            self.switch_workspace(ws);
        }
        self.scene.raise(frame);
        self.restack();
    }

    /// Restore the window minimized last on this workspace.
    pub(super) fn restore_last(&mut self) {
        let last = self.wm.minimized().iter().rev().copied().find(|&f| self.wm.restorable(&self.scene, f));
        if let Some(frame) = last {
            self.restore(frame);
        }
    }

    /// Raise the bottom-most window of the top window's app, so that repeating
    /// this visits each of its windows.
    pub(super) fn raise_next_of_app(&mut self) {
        let app_of = |d: &Desktop, f: NodeId| d.apps.window_of(f).and_then(|w| d.apps.app_of_window(w));
        let Some(app) = self.top_window().and_then(|f| app_of(self, f)) else { return };
        let next = self.scene.top_level().iter().copied().find(|&f| {
            wm::is_window(&self.scene, f)
                && !wm::is_desktop_widget(&self.scene, f)
                && app_of(self, f).as_ref() == Some(&app)
        });
        if let Some(frame) = next {
            self.scene.raise(frame);
            self.restack();
        }
    }

    /// Send the topmost window to workspace `n`.
    pub(super) fn move_top_window(&mut self, n: u32) {
        let Some(window) = self.top_window() else { return };
        self.set(window, json!({"workspace": n}));
        self.switch_workspace(self.workspace);
    }

    pub(super) fn maximize_top(&mut self) {
        if let Some(window) = self.top_window().and_then(|f| self.apps.window_of(f)) {
            self.toggle_maximize(window);
        }
    }

    /// Maximize app window `window`, or put it back, zooming: what it looked like
    /// before grows or shrinks into its new place, crossfading into it laid out
    /// at its new size.
    pub(super) fn toggle_maximize(&mut self, window: u64) {
        self.zoom_to(window, |apps, scene| apps.toggle_maximize(scene, window));
    }

    /// Tile or center the topmost window.
    pub(super) fn place_top(&mut self, place: crate::apps::Place) {
        let top = self.top_window().filter(|&f| !self.apps.is_floating(f));
        if let Some(window) = top.and_then(|f| self.apps.window_of(f)) {
            self.zoom_to(window, |apps, scene| apps.tile(scene, window, place));
        }
    }

    /// Change app window `window`'s place and size with `change`, zooming.
    pub(super) fn zoom_to(
        &mut self,
        window: u64,
        change: impl FnOnce(&mut Apps, &mut Scene) -> Option<Reply>,
    ) {
        let Some(frame) = self.apps.frame_of(window) else { return };
        let before = self.scene.local_rect(frame);
        let snapshot = self.scene.snapshot(frame);
        let reply = change(&mut self.apps, &mut self.scene);
        let after = self.scene.local_rect(frame);
        match (snapshot, before, after) {
            (Some((snap, from)), Some(b), Some(a)) if reply.is_some() => {
                // On screen, where the frame now is.
                let to = Rect { x: from.x + a.x - b.x, y: from.y + a.y - b.y, w: a.w, h: a.h };
                let (out, zoom) = crate::winanim::zoom(self.scene.reduce_motion(), from, to);
                self.scene.animate_window(snap, out);
                if let Some(zoom) = zoom {
                    self.scene.animate_window(frame, zoom);
                }
            }
            (Some((snap, _)), ..) => self.scene.drop_ghost(snap),
            _ => {}
        }
        self.send(reply);
    }

    /// Show the window switcher for a moment, with `raised` highlighted.
    pub(super) fn show_switcher(&mut self, raised: Option<NodeId>) {
        let windows: Vec<(NodeId, String)> = self
            .scene
            .top_level()
            .iter()
            .rev()
            .copied()
            .filter(|&id| wm::is_window(&self.scene, id) || self.wm.restorable(&self.scene, id))
            .filter(|&id| !wm::is_desktop_widget(&self.scene, id))
            .map(|id| {
                let title = self.prop(id, "title").and_then(Value::as_str).unwrap_or("Window");
                let title =
                    if self.wm.is_minimized(id) { format!("{title} (minimized)") } else { title.to_owned() };
                (id, title)
            })
            .take(8)
            .collect();
        let chosen = windows.iter().position(|(id, _)| Some(*id) == raised);
        self.show_list(windows.into_iter().map(|(_, title)| title).collect(), chosen);
    }

    /// Say `text` for a moment, where the window switcher shows.
    pub(super) fn show_note(&mut self, text: &str) {
        self.show_list(vec![text.to_owned()], None);
    }

    /// Show `rows` for a moment in the middle of the screen, the `chosen`th marked.
    fn show_list(&mut self, rows: Vec<String>, chosen: Option<usize>) {
        let showing = self.switcher_until.is_some();
        self.scene.apply(SceneOp::Destroy { id: SWITCHER });
        if rows.is_empty() {
            return;
        }
        let (sw, sh) = self.seat.bounds();
        let (w, h) = (320.0, rows.len() as f32 * ROW + 16.0);
        let mut ops = vec![
            create(
                SWITCHER,
                NodeKind::Group,
                json!({"x": (sw - w) / 2.0, "y": (sh - h) / 3.0, "w": w, "h": h}),
            ),
            create(
                SWITCHER + 1,
                NodeKind::Rect,
                json!({"w": w, "h": h, "color": "$surface", "radius": theme::radius::L, "border_color": "$border", "border_width": 1}),
            ),
            insert(SWITCHER, SWITCHER + 1),
            insert(ROOT, SWITCHER),
        ];
        for (i, text) in rows.iter().enumerate() {
            let y = 8.0 + i as f32 * ROW;
            if Some(i) == chosen {
                ops.push(create(SWITCHER + 2, NodeKind::Rect, json!({"x": 8, "y": y, "w": w - 16.0, "h": ROW, "color": "$selection", "radius": theme::radius::S})));
                ops.push(insert(SWITCHER, SWITCHER + 2));
            }
            let t = SWITCHER + 10 + i as NodeId;
            ops.push(create(t, NodeKind::Text, json!({"x": 18, "y": y + 5.0, "w": w - 36.0, "h": 18, "text": text, "size": 14, "color": "$text"})));
            ops.push(insert(SWITCHER, t));
        }
        self.scene.apply_all(ops);
        self.switcher_until = Some(Instant::now() + SWITCHER_SHOWS);
        if !showing {
            self.fade_in(SWITCHER);
        }
    }

    // --- Time ----------------------------------------------------------------------
}
