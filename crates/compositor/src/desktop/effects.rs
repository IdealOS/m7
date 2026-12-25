//! The desktop background, and the snow that settles on windows and gets shaken off.

use super::*;

impl Desktop {
    /// Show `bg` on the desktop from now on.
    pub(super) fn set_background(&mut self, bg: Background) {
        if bg == self.background {
            return;
        }
        log::info!("desktop: background {bg:?}");
        // Snow turned to settle or not falls on as it was. Caps that no longer
        // settle melt away (see Desktop::melt_snow_caps).
        let same_snow = self.background.same_but_settling(&bg);
        self.background = bg;
        if same_snow {
            return;
        }
        self.background_clock.reset();
        self.snowfall.reset();
        self.background_pending = true;
        self.apply_background();
    }

    /// The database has no blob `hash`: if the background shows it, show the theme's
    /// instead of an empty screen, until the setting changes.
    pub(super) fn background_missing(&mut self, hash: &str) {
        let photo = self.background.photo().is_some_and(|(blob, _)| blob == hash);
        let map = self.background.globe_maps().is_some_and(|(day, night)| day == hash || night == hash);
        if photo || map {
            log::warn!("desktop: the {}'s picture is gone from the database", self.background.kind());
            self.set_background(Background::Theme);
        }
    }

    /// Put `grain` (0 to 1, the `desktop.grain` setting) over the background from now on.
    pub(super) fn set_background_grain(&mut self, grain: f32) {
        if grain == self.background_grain {
            return;
        }
        log::info!("desktop: background grain {grain}");
        self.background_grain = grain;
        self.background_pending = true;
        self.apply_background();
    }

    /// Put the background on the desktop's nodes: its rect's props and, for a
    /// photo, an image node over the rect, or for the globe a shader node (made,
    /// changed or taken away). Waits, still pending, while there's no desktop rect
    /// yet.
    pub(super) fn apply_background(&mut self) {
        let Some(desktop) = self.scene.node(DESKTOP) else { return };
        let (w, h) = (num(&desktop.props, "w", 0.0), num(&desktop.props, "h", 0.0));
        self.background_pending = false;
        let props = self.background.desktop_props(self.background_clock.seconds(), self.background_grain);
        self.set(DESKTOP, props);
        let photo = self.background.photo().map(|(blob, fit)| (blob.to_owned(), fit));
        // A new node for each photo, so it's fetched (as the compositor) and decoded
        // for the screen like any new image.
        if self.scene.node(DESKTOP_PHOTO).is_some() {
            self.scene.apply(SceneOp::Destroy { id: DESKTOP_PHOTO });
        }
        if let Some((blob, fit)) = photo {
            let props = json!({"x": 0, "y": 0, "w": w, "h": h, "blob": blob, "fit": fit.name()});
            let props = props.as_object().cloned().unwrap_or_default();
            self.scene.apply(SceneOp::Create { id: DESKTOP_PHOTO, kind: NodeKind::Image, props });
            // Just over the desktop's rect, under everything else.
            let index = self.scene.top_level().iter().position(|&c| c == DESKTOP).map_or(0, |i| i + 1);
            self.scene.apply(SceneOp::Insert { parent: ROOT, child: DESKTOP_PHOTO, index });
            self.load_bound(&[DESKTOP_PHOTO]);
        } else if let Some((day, night)) = self.background.globe_maps() {
            let mut props = background::globe_square(w, h);
            props["effect"] = json!("globe");
            props["blob"] = json!(day);
            props["backdrop"] = json!(night);
            props["params"] = self.globe_params().unwrap_or(Value::Null);
            let props = props.as_object().cloned().unwrap_or_default();
            self.scene.apply(SceneOp::Create { id: DESKTOP_PHOTO, kind: NodeKind::Shader, props });
            let index = self.scene.top_level().iter().position(|&c| c == DESKTOP).map_or(0, |i| i + 1);
            self.scene.apply(SceneOp::Insert { parent: ROOT, child: DESKTOP_PHOTO, index });
            self.load_bound(&[DESKTOP_PHOTO]);
        }
    }

    /// The globe's effect parameters now, while the background is the globe.
    fn globe_params(&self) -> Option<Value> {
        let now = self.wall_clock();
        self.background.globe_params(now, self.home(now))
    }

    /// What's known of where the user is, at `now`.
    pub(super) fn home(&self, now: SystemTime) -> background::Home {
        background::Home {
            place: self.home_place,
            zone_city: self.zone_city,
            utc_offset: crate::shell::utc_offset(now, self.time_zone.as_ref()),
        }
    }

    /// Where the user is changed: the globe, if it shows, turns to face them now.
    pub(super) fn globe_moved(&mut self) {
        if self.scene.node(DESKTOP_PHOTO).is_some()
            && let Some(params) = self.globe_params()
        {
            self.set(DESKTOP_PHOTO, json!({"params": params}));
        }
    }

    /// Whether an animated background moves now. It pauses while the screen
    /// sleeps, while windows hide the whole desktop, while a window is moved or
    /// resized (so the drag has the GPU), and with reduce motion on. On a plane of
    /// its own (#716) a window moved costs the GPU nothing, so it moves on then.
    pub(super) fn background_running(&self) -> bool {
        self.background_paused().is_none()
    }

    /// Why an animated background isn't moving now, if it isn't.
    pub(super) fn background_paused(&self) -> Option<&'static str> {
        if self.asleep() {
            Some("the screen is asleep")
        } else if self.scene.reduce_motion() {
            Some("reduce motion is on")
        } else if self.desktop_covered {
            Some("windows cover the desktop")
        } else if self.background_drag_pause
            && ((self.wm.is_dragging() && self.background_on_plane.is_none())
                || matches!(self.drag, Some(Drag::Resize { .. })))
        {
            Some("a window is being moved or resized")
        } else {
            None
        }
    }

    /// A frame was drawn at `at` and took `cost`. If the background moved on
    /// since the last one, it was drawn for the background, and counts towards
    /// what the Inspector shows it costs.
    pub fn drew_frame(&mut self, at: Instant, cost: Duration) {
        if std::mem::take(&mut self.background_stepped) {
            self.background_meter.record(at, cost);
        }
    }

    /// What the background is and what animating it cost over the last second.
    pub(super) fn background_report(&mut self, now: Instant) -> protocol::scene::InspectBackgroundResult {
        let rate = self.background_rate();
        let (frames, frame_ms, share) = self.background_meter.last_second(now);
        protocol::scene::InspectBackgroundResult {
            kind: self.background.kind().into(),
            rate: rate.map(|r| 1.0 / r.as_secs_f64()),
            paused: rate.and(self.background_paused()).map(Into::into),
            frames,
            frame_ms,
            share,
            settled: self.settled_snow(),
        }
    }

    /// The snow on windows' tops, if there's any.
    pub(super) fn settled_snow(&self) -> Option<protocol::scene::SettledSnow> {
        let capped: Vec<&Cap> = self.snow_caps.values().map(|(c, _)| c).filter(|c| !c.is_bare()).collect();
        (!capped.is_empty()).then(|| protocol::scene::SettledSnow {
            windows: capped.len() as u32,
            area: capped.iter().map(|c| f64::from(c.area())).sum(),
            deepest: capped.iter().flat_map(|c| c.heights()).fold(0.0, |a, h| a.max(f64::from(*h))),
        })
    }

    /// Whether an animated background pauses while a window is moved or resized:
    /// on unless turned off to measure what that saves.
    pub fn set_background_drag_pause(&mut self, on: bool) {
        self.background_drag_pause = on;
    }

    /// Give animated backgrounds a budget of pixels a second to redraw in, on a
    /// slow GPU (see [`background::budget_for`]); `None` takes it away.
    pub fn set_animation_budget(&mut self, pixels_per_second: Option<f64>) {
        self.animation_budget = pixels_per_second;
    }

    /// How often the background changes: as often as its kind does, unless that
    /// would redraw more than the budget allows. `None` for one that doesn't.
    pub fn background_rate(&self) -> Option<Duration> {
        let rate = self.background.rate()?;
        let scale = f64::from(self.background_on_plane.unwrap_or(1.0));
        Some(background::within_budget(rate, self.background_pixels * scale * scale, self.animation_budget))
    }

    /// The KMS backend draws the background on a plane of its own (#716), at
    /// `scale` of the screen's size, or (`None`) with the frame. A change says so
    /// once.
    pub fn set_background_on_plane(&mut self, scale: Option<f32>) {
        if scale != self.background_on_plane {
            match scale {
                Some(s) => log::info!("desktop: the background is on its own plane, at {s}x"),
                None => log::info!("desktop: the background is drawn with the frame"),
            }
            self.background_on_plane = scale;
        }
    }

    /// The snow to draw on the background plane now, while it's there (see
    /// [`Desktop::set_background_on_plane`]): its steps don't dirty the scene.
    pub fn plane_particles(&self) -> Option<background::Particles> {
        self.background_on_plane?;
        self.background.particles(self.background_clock.seconds())
    }

    /// The photo node over the desktop, while the background is a photo or the
    /// globe: the background plane shows it with the desktop's own rect (#716).
    pub fn background_photo(&self) -> Option<NodeId> {
        (self.background.photo().is_some() || self.background.globe_maps().is_some()).then_some(DESKTOP_PHOTO)
    }

    /// Move an animated background on, when it's due; and keep a photo the
    /// desktop's size, and the globe in its middle.
    pub(super) fn tick_background(&mut self, now: Instant) {
        if self.background_pending {
            self.apply_background();
        }
        if (self.background.photo().is_some() || self.background.globe_maps().is_some())
            && let (Some(d), Some(p)) = (self.scene.node(DESKTOP), self.scene.node(DESKTOP_PHOTO))
        {
            let (w, h) = (num(&d.props, "w", 0.0), num(&d.props, "h", 0.0));
            let want = if self.background.photo().is_some() {
                json!({"x": 0.0, "y": 0.0, "w": w, "h": h})
            } else {
                background::globe_square(w, h)
            };
            let has = ["x", "y", "w", "h"].map(|k| num(&p.props, k, 0.0));
            if ["x", "y", "w", "h"].map(|k| want[k].as_f64().unwrap_or(0.0) as f32) != has {
                self.set(DESKTOP_PHOTO, want);
            }
        }
        let Some(rate) = self.background_rate() else { return };
        let running = self.background_running();
        let moved = match self.held_time {
            Some((_, seconds)) => self.background_clock.hold(seconds),
            None => self.background_clock.tick(now, running, rate),
        };
        if moved {
            self.background_stepped = true;
            if self.background.particles(0.0).is_some() {
                // Not on windows while one is moved (snow falls on, on its plane):
                // caps that grow would redraw the window being moved.
                let landed = !self.wm.is_dragging() && self.settle_snow();
                // The time is in the draw list (see Desktop::draw_list). On its
                // plane the backend takes it from Desktop::plane_particles instead,
                // and the frame is drawn only for snow that landed.
                if self.background_on_plane.is_none() || landed {
                    self.scene.mark_dirty();
                }
            } else if let Some(params) = self.globe_params() {
                // The sun's place by the wall clock, not the animation's: right
                // at once after a pause.
                if self.scene.node(DESKTOP_PHOTO).is_some() {
                    self.set(DESKTOP_PHOTO, json!({"params": params}));
                }
            } else {
                let props =
                    self.background.desktop_props(self.background_clock.seconds(), self.background_grain);
                self.set(DESKTOP, props);
            }
        }
    }

    /// After the pointer moved: watch the window being moved, if one is, for
    /// shakes.
    pub(super) fn watch_shaking(&mut self, now: Instant) {
        match self.wm.dragged().and_then(|f| Some((f, self.scene.local_rect(f)?))) {
            Some((frame, rect)) => self.shake_window(frame, now, rect.x, rect.y),
            None => self.shaking = None,
        }
    }

    /// Window `frame`, being moved, is at (`x`, `y`) at `now`. A shake knocks
    /// some of its snow off: flying off with the window's jolt, or, with reduce
    /// motion on, just gone.
    pub(super) fn shake_window(&mut self, frame: NodeId, now: Instant, x: f32, y: f32) {
        if self.shaking.as_ref().is_none_or(|(f, ..)| *f != frame) {
            self.shaking = Some((frame, crate::shake::Shake::default(), now));
        }
        let Some((_, shake, since)) = &mut self.shaking else { return };
        let Some(jolt) = shake.moved(now.saturating_duration_since(*since).as_secs_f64(), x, y) else {
            return;
        };
        let Some((cap, _)) = self.snow_caps.get_mut(&frame) else { return };
        if cap.is_bare() {
            return;
        }
        let mut shed = Vec::new();
        cap.shed(jolt.share, jolt.lean, &mut shed);
        if !self.scene.reduce_motion() {
            self.burst.knock(&shed, [x, y], jolt.velocity);
        }
        self.scene.mark_dirty();
    }

    /// Land the snow that fell since the last step on windows' tops: fit each
    /// window's cap to it (made, moved with it, resized, or dropped with the
    /// window), then add the flakes that crossed its edge.
    /// Returns whether any landed, which changes the caps.
    pub(super) fn settle_snow(&mut self) -> bool {
        if !self.background.settles() {
            return false;
        }
        let Some(snow) = self.background.particles(self.background_clock.seconds()) else { return false };
        let Some(screen) = self.scene.local_rect(DESKTOP) else { return false };
        let scale = self.pixel_scale;
        let size = ((screen.w * scale).round() as u32, (screen.h * scale).round() as u32);
        let edges = self.snow_edges();
        self.fit_snow_caps();
        let mut landed = Vec::new();
        self.snowfall.step(snow, scale, size, &edges, &mut landed);
        // What rolls off a full cap just goes: as particles, a full cap in heavy
        // snow would ask for frames all the time.
        let mut shed = Vec::new();
        let any = !landed.is_empty();
        for Landing { edge, x, area } in landed {
            if let Some((cap, _)) = self.snow_caps.get_mut(&edges[edge].key) {
                cap.land(x, area, &mut shed);
            }
        }
        any
    }

    /// Fit the caps to the windows: a bare one for a new window, the snow kept
    /// where it is on the screen when one is resized (and carried along when it's
    /// moved), none for one that's gone.
    pub(super) fn fit_snow_caps(&mut self) {
        let windows: Vec<(NodeId, Rect)> = self
            .scene
            .top_level()
            .iter()
            .filter(|&&f| wm::is_window(&self.scene, f))
            .filter_map(|&f| Some((f, self.scene.local_rect(f)?)))
            .collect();
        self.snow_caps.retain(|f, _| windows.iter().any(|(w, _)| w == f));
        for (frame, r) in windows {
            self.snow_caps.entry(frame).or_insert_with(|| (Cap::new(r.w), r));
            self.fit_snow_cap(frame, r);
        }
    }

    /// Fit window `frame`'s cap to its rect `r`: carried along when it's moved,
    /// and when it's resized, the snow kept where it is on the screen. What's no
    /// longer over the window spills off as particles (with reduce motion on, it
    /// just goes).
    pub(super) fn fit_snow_cap(&mut self, frame: NodeId, r: Rect) {
        let Some((cap, at)) = self.snow_caps.get_mut(&frame) else { return };
        let mut shed = Vec::new();
        if (at.w - r.w).abs() > 0.01 {
            // Dragging the left edge moves it and keeps the right one where it
            // was; any other resize keeps the left one.
            let right_kept = (at.x + at.w - (r.x + r.w)).abs() < 0.5;
            cap.resize(if right_kept { r.x - at.x } else { 0.0 }, r.w, &mut shed);
        }
        *at = r;
        if !shed.is_empty() && !self.scene.reduce_motion() {
            self.burst.knock(&shed, [r.x, r.y], [0.0, 0.0]);
            self.scene.mark_dirty();
        }
    }

    /// Window `frame` is closing or being minimized: its snow bursts off it all
    /// at once. With reduce motion on, it fades with the window instead (its
    /// layer has the window's effect) and is forgotten once the window's gone.
    pub(super) fn spill_snow_cap(&mut self, frame: NodeId) {
        if self.scene.reduce_motion() {
            return;
        }
        let Some((mut cap, at)) = self.snow_caps.remove(&frame) else { return };
        let r = self.scene.local_rect(frame).unwrap_or(at);
        let mut shed = Vec::new();
        cap.shed(1.0, 0.0, &mut shed);
        self.burst.knock(&shed, [r.x, r.y], [0.0, 0.0]);
        self.scene.mark_dirty();
    }

    /// Whether caps are melting away: snow no longer settles (it stopped, or the
    /// setting was turned off).
    pub(super) fn snow_caps_melting(&self) -> bool {
        !self.snow_caps.is_empty() && !self.background.settles()
    }

    /// Melt the caps `dt` seconds more, forgetting those all gone.
    pub(super) fn melt_snow_caps(&mut self, dt: f32) {
        for (cap, _) in self.snow_caps.values_mut() {
            cap.melt(dt);
        }
        self.snow_caps.retain(|_, (cap, _)| !cap.is_bare());
        self.scene.mark_dirty();
    }

    /// Give every window as much snow as its top holds, whatever the background
    /// (for benchmarks: what drawing caps costs).
    pub fn fill_snow_caps(&mut self) {
        for &frame in self.scene.top_level() {
            if wm::is_window(&self.scene, frame)
                && let Some(r) = self.scene.local_rect(frame)
            {
                self.snow_caps.insert(frame, (Cap::full(r.w), r));
            }
        }
    }

    /// How many clumps of knocked-off snow, and sparkles, are flying.
    pub fn flying_snow(&self) -> usize {
        self.burst.len()
    }

    /// Knock `share` of every window's snow off at once, flying up and right: for
    /// drag-bench, to picture and price a burst.
    pub fn knock_snow_off(&mut self, share: f32) {
        let mut shed = Vec::new();
        for (&frame, (cap, _)) in &mut self.snow_caps {
            let Some(r) = self.scene.local_rect(frame) else { continue };
            shed.clear();
            cap.shed(share, 0.0, &mut shed);
            self.burst.knock(&shed, [r.x, r.y], [700.0, -150.0]);
        }
        self.scene.mark_dirty();
    }

    /// The windows' top edges where snow can land: open where no other window,
    /// and nothing else over the window (the top bar), holds the line just above
    /// the edge (see [`crate::snowfall`]). None for a maximized window, whose top
    /// is under the bar.
    pub(super) fn snow_edges(&self) -> Vec<Edge<NodeId>> {
        let top = self.scene.top_level();
        let shown = |id: NodeId| {
            self.scene.node(id).is_some_and(|n| n.props.get("hidden").and_then(Value::as_bool) != Some(true))
        };
        let mut edges = Vec::new();
        for (k, &frame) in top.iter().enumerate() {
            if !wm::is_window(&self.scene, frame)
                || self
                    .apps
                    .window_of(frame)
                    .is_some_and(|w| self.apps.is_maximized(w) || self.apps.fills_screen(w))
            {
                continue;
            }
            let Some(r) = self.scene.local_rect(frame) else { continue };
            let line = r.y - 0.5;
            if line <= 0.0 {
                continue;
            }
            let over = top
                .iter()
                .enumerate()
                .filter(|&(j, &o)| o != frame && (wm::is_window(&self.scene, o) || (j > k && shown(o))))
                .filter_map(|(_, &o)| self.scene.local_rect(o))
                .filter(|o| o.y <= line && line < o.y + o.h)
                .map(|o| [o.x, o.x + o.w]);
            edges.push(Edge::new(frame, r.x, r.y, r.w, over));
        }
        edges
    }

    /// Where the desktop shows in `list`: the desktop's layer (the first) less the
    /// opaque parts of what's over it. Only big quads are looked at (window bodies,
    /// bars, panes): small ones hide little and there are many.
    pub(super) fn desktop_shows(list: &crate::scene::DrawList) -> Vec<Rect> {
        use crate::occlusion::{Cover, Px};
        const BIG: f32 = 48.0 * 48.0;
        let Some(screen) = list.layers.first().and_then(|l| l.quads.first()).map(|q| q.rect) else {
            return Vec::new();
        };
        let extent = Px::xywh([screen.x, screen.y, screen.w, screen.h]);
        let mut cover = Cover::default();
        for layer in list.layers.iter().skip(1).filter(|l| l.effect.is_none()) {
            for q in layer.quads.iter().filter(|q| q.rect.area() >= BIG) {
                cover.add(q, 1.0, &extent);
            }
        }
        cover
            .visible(extent)
            .into_iter()
            .map(|p| {
                let [x, y, w, h] = p.to_xywh();
                Rect { x, y, w, h }
            })
            .collect()
    }

    // --- The bus ---------------------------------------------------------------------
}
