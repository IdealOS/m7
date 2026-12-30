//! Each frame's tick: animations, restyling, fading windows in, and when to wake next.

use super::*;

impl Desktop {
    /// Move animations along to `now`: transitions, coasting scroll views, the
    /// switcher's timeout, the clock. Returns whether something is still animating.
    /// The KMS backend passes when the frame will reach the screen (the next vblank).
    pub fn tick(&mut self, now: Instant) -> bool {
        self.take_decoded();
        self.expire_idle_images(now);
        // A size the resizing app hasn't heard yet, held back by LIVE_RESIZE: the
        // pointer may have stopped, so send it now it's due ([`Desktop::take_outs`]).
        if let Some(Drag::Resize { last, told, .. }) = &mut self.drag
            && last.is_some()
            && told.is_none_or(|t| now.saturating_duration_since(t) >= LIVE_RESIZE)
        {
            *told = Some(now);
            let reply = last.take();
            self.send(reply);
        }
        let moving = self.scene.tick(now);
        let dt = self.last_tick.map_or(0.0, |t| now.saturating_duration_since(t).as_secs_f32()).min(0.1);
        self.last_tick = Some(now);
        let mut still = Vec::new();
        for (node, v) in std::mem::take(&mut self.coasting) {
            if self.scene.node(node).is_none() {
                continue;
            }
            let before = self.prop(node, "_scroll").and_then(Value::as_f64).unwrap_or(0.0);
            self.scroll_by(node, v * dt);
            let after = self.prop(node, "_scroll").and_then(Value::as_f64).unwrap_or(0.0);
            // Friction; and stop at either end.
            let v = v * (-4.0 * dt).exp();
            if v.abs() > 20.0 && (dt == 0.0 || before != after) {
                still.push((node, v));
            }
        }
        self.coasting = still;
        // Holding a dragged row near a list's edge scrolls the list.
        let mut reordering = false;
        if let Some(Drag::Reorder(r)) = self.drag
            && r.active
            && r.speed != 0.0
        {
            self.scroll_by(r.list, r.speed * dt);
            let r = self.track_reorder(r);
            self.drag = Some(Drag::Reorder(r));
            reordering = r.speed != 0.0;
        }
        if self.settling.as_ref().is_some_and(|s| now >= s.until) {
            self.settle();
        }
        self.close_overdue(now);
        self.report_windows(now);
        self.settle_zooms(now);
        self.sharpen_zooms(now);
        self.rest_pointer(now);
        if self.switcher_until.is_some_and(|t| now >= t) {
            self.switcher_until = None;
            self.scene.apply(SceneOp::Destroy { id: SWITCHER });
        }
        // Apps that are slow to send their first frame: their window's frame and
        // title fade in without it.
        let due: Vec<NodeId> = self.revealing.iter().filter(|(_, t)| now >= **t).map(|(f, _)| *f).collect();
        for frame in due {
            self.reveal(frame);
        }
        if self.scene.node(TOP_BAR).is_some() {
            let clock = shell::clock_text(self.wall_clock(), self.time_zone.as_ref());
            shell::set_clock(&mut self.scene, &clock);
        }
        if self.inspector.tick(now) {
            self.scene.mark_dirty();
        }
        self.tick_background(now);
        if self.shader_live {
            self.scene.mark_dirty();
        }
        if !self.burst.is_empty() {
            self.burst.step(dt);
            self.scene.mark_dirty();
        }
        let melting = self.snow_caps_melting();
        if melting {
            self.melt_snow_caps(dt);
        }
        let clock = self.wall_clock();
        if self.night.tick(now, clock, &self.home(clock), self.scene.reduce_motion()) {
            self.scene.mark_dirty();
        }
        if self.idle_sleep_at().is_some_and(|t| now >= t) {
            log::info!("desktop: no input for a while");
            self.sleep();
        }
        self.tick_battery(now);
        self.tick_idle(now, || crate::idle::remote_login("/".as_ref()));
        self.tick_lid(now, crate::lid::closed);
        moving || !self.coasting.is_empty() || reordering || !self.burst.is_empty() || melting
    }

    /// Edits to style sheets arrived: apply each, as a browser would, leaving out
    /// only what has a mistake.
    pub(super) fn take_style_sheets(&mut self, sheets: Vec<(String, String)>) {
        let parse = |target: &str, css: &str| -> Option<std::sync::Arc<crate::style::Sheet>> {
            if css.trim().is_empty() {
                return None;
            }
            let parsed = crate::style::Sheet::parse(css);
            // Expected mid-edit (each keystroke arrives); `osctl style set` and
            // `check_style` say where each is.
            for e in &parsed.errors {
                log::debug!("style: edits to {target}: left out {e}");
            }
            Some(std::sync::Arc::new(parsed.sheet))
        };
        let system = sheets.iter().find(|(t, _)| t == "system");
        self.scene.set_system_edits(system.and_then(|(t, css)| parse(t, css)));
        let mut apps = HashMap::new();
        for (target, css) in &sheets {
            let Some(app) = target.strip_prefix("app:") else { continue };
            if let Some(sheet) = parse(target, css) {
                apps.insert(app.to_owned(), sheet);
            }
        }
        self.style_edits = apps;
        self.window_styles.retain(|content, _| self.scene.node(*content).is_some());
        let windows: Vec<NodeId> = self.window_styles.keys().copied().collect();
        for content in windows {
            self.restyle_window(content);
        }
    }

    /// Give window content area `content` its app's sheet: the one it opened with,
    /// then any edits.
    pub(super) fn restyle_window(&mut self, content: NodeId) {
        let Some((app, own)) = self.window_styles.get(&content) else { return };
        let edits = app.as_ref().and_then(|a| self.style_edits.get(a));
        let sheet = match (own, edits) {
            (Some(own), Some(e)) => Some(std::sync::Arc::new(own.then(e))),
            (Some(own), None) => Some(own.clone()),
            (None, Some(e)) => Some(e.clone()),
            (None, None) => None,
        };
        self.scene.set_app_style(content, sheet);
    }

    /// Fade node `root` and everything in it in: each colour prop from transparent
    /// to its colour. For the compositor's own menus and switcher, which are plain
    /// rects and text (a whole window can't fade until windows are textures).
    pub(super) fn fade_in(&mut self, root: NodeId) {
        let ids: Vec<NodeId> = self.scene.paint_order(root).into_iter().map(|(id, ..)| id).collect();
        for id in ids {
            for prop in ["color", "text_color", "border_color"] {
                let Some(text) = self.prop(id, prop).and_then(Value::as_str).map(str::to_owned) else {
                    continue;
                };
                if let Some(c) = self.scene.style(id).resolve(&text) {
                    let clear = crate::scene::Rgba([c.0[0], c.0[1], c.0[2], 0]);
                    self.scene.animate_from(
                        id,
                        prop,
                        crate::anim::Val::Color(clear),
                        crate::anim::STATE_FADE,
                        crate::anim::Ease::Out,
                    );
                }
            }
        }
    }

    /// When [`Desktop::tick`] next has something to do.
    pub fn next_wake(&self, now: Instant) -> Instant {
        let reordering = matches!(self.drag, Some(Drag::Reorder(r)) if r.active && r.speed != 0.0);
        // Images being decoded are looked for each frame until they're all shown.
        if !self.coasting.is_empty()
            || self.scene.animating()
            || reordering
            || self.decoding_images()
            || !self.burst.is_empty()
            || self.snow_caps_melting()
            || self.shader_live
        {
            return now + Duration::from_millis(16);
        }
        let secs = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let minute = now + Duration::from_secs(60 - secs % 60);
        let wake = self.switcher_until.map_or(minute, |t| t.min(minute));
        let wake = self.pointer_rests_at(now).map_or(wake, |t| t.min(wake));
        let wake = self.next_overdue().map_or(wake, |t| t.min(wake));
        let wake = self.idle_images_due().map_or(wake, |t| t.min(wake));
        let wake = self.returning.next_report().map_or(wake, |t| t.min(wake));
        let wake = self.settling.as_ref().map_or(wake, |s| s.until.min(wake));
        let wake = self.revealing.values().fold(wake, |w, t| w.min(*t));
        let wake = self.zooming.values().fold(wake, |w, t| {
            let stops = if self.soft { (*t + ZOOM_STOPS).max(now + Duration::from_millis(16)) } else { w };
            w.min(stops).min((*t + ZOOM_SETTLES).max(now + Duration::from_millis(1)))
        });
        let wake = match &self.drag {
            Some(Drag::Resize { last: Some(_), told: Some(t), .. }) => wake.min(*t + LIVE_RESIZE),
            _ => wake,
        };
        let wake = match self.background_rate() {
            Some(_) if self.background_running() => {
                wake.min(self.background_clock.next_wake().unwrap_or(now))
            }
            _ => wake,
        };
        let wake = self.idle_sleep_at().map_or(wake, |t| t.min(wake));
        let wake = self.sleep_due().map_or(wake, |t| t.min(wake));
        let wake = self.idle_due().map_or(wake, |t| t.min(wake));
        let wake = self.low_battery.due().map_or(wake, |t| t.min(wake));
        let wake = self.night.next_wake().map_or(wake, |t| t.min(wake));
        self.inspector.next_wake().map_or(wake, |t| t.min(wake))
    }

    // --- The desktop background ------------------------------------------------------
}
