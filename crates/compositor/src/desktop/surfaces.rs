//! Surfaces drawn by other processes, and terminals.

use std::collections::hash_map::Entry;

use super::*;

impl Desktop {
    /// Note new surface node `node`'s session; it's attached once it has a size.
    pub(super) fn new_surface(&mut self, node: NodeId) {
        let text = |s: &Self, k: &str| s.prop(node, k).and_then(Value::as_str).map(str::to_owned);
        let Some(session) = text(self, "id") else {
            log::warn!("surface: a surface node needs an `id`");
            return;
        };
        let owner = self.apps.owner_of(node);
        let Some(service) = text(self, "service") else {
            // Pixels the app draws itself, for one node at a time: this one now.
            for old in self.own_surfaces(owner.as_deref(), &session) {
                let key = self.surfaces.remove(&old).and_then(|v| v.key);
                self.clear_surface(old, key);
            }
            self.surfaces.insert(node, surface::View::new(String::new(), session, owner));
            return;
        };
        // Only system services claim names, and each checks the session is the
        // app's; still, keep names to what a service could be called.
        if service.is_empty()
            || service.len() > 64
            || !service.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            log::warn!("surface: {service:?} isn't a service name");
            return;
        }
        self.surfaces.insert(node, surface::View::new(service, session, owner));
    }

    /// The nodes showing surface `session` that app `owner` draws itself.
    fn own_surfaces(&self, owner: Option<&str>, session: &str) -> Vec<NodeId> {
        let shows = |v: &surface::View| v.is_own() && v.app.as_deref() == owner && v.session == session;
        self.surfaces.iter().filter(|(_, v)| shows(v)).map(|(&n, _)| n).collect()
    }

    /// Take the frame `key` off surface node `node`.
    pub(super) fn clear_surface(&mut self, node: NodeId, key: Option<String>) {
        if let Some(key) = key {
            self.images.remove(&key);
        }
        if self.scene.node(node).is_some() {
            self.set(node, json!({"_frame": Value::Null}));
        }
    }

    /// `from` offers a surface it draws itself, as request `id`: the node that
    /// shows it, if there's one already, gives it its size.
    pub(super) fn offer_surface(
        &mut self,
        id: u64,
        from: &Sender,
        params: protocol::surface::OfferSurfaceParams,
    ) -> Result<(), String> {
        let owner = crate::apps::owner_name(from).ok_or("only apps draw surfaces of their own")?;
        if params.id.is_empty() || params.id.len() > 64 {
            return Err("a surface's id is 1 to 64 bytes".into());
        }
        if self.offers.keys().filter(|(app, _)| *app == owner).count() >= protocol::surface::MAX_OFFERED {
            return Err(format!("at most {} surfaces at once", protocol::surface::MAX_OFFERED));
        }
        match self.offers.entry((owner, params.id)) {
            Entry::Occupied(e) => return Err(format!("surface {:?} is offered already", e.key().1)),
            Entry::Vacant(e) => e.insert(id),
        };
        self.size_surfaces();
        Ok(())
    }

    /// The app cancelled request `id`, or went: whether that was a surface it drew.
    pub(super) fn withdraw_surface(&mut self, id: u64) -> bool {
        let Some(offer) = self.offers.iter().find(|(_, r)| **r == id).map(|(o, _)| o.clone()) else {
            return false;
        };
        self.offers.remove(&offer);
        for node in self.own_surfaces(Some(&offer.0), &offer.1) {
            // Blank until it's offered again.
            let view = self.surfaces.get_mut(&node).expect("listed");
            (view.asked, view.visible) = (None, true);
            let key = view.key.take();
            self.clear_surface(node, key);
        }
        true
    }

    /// Show a frame `from` drew on a surface of its own. One whose node has gone is
    /// dropped, as the app may not know yet.
    pub(super) fn draw_surface(
        &mut self,
        from: Option<&Sender>,
        params: Value,
        fds: Vec<std::os::fd::OwnedFd>,
    ) -> Result<(), String> {
        use protocol::surface::SurfacePart;
        let p: protocol::surface::DrawSurfaceParams = parse(params)?;
        let owner = from.and_then(crate::apps::owner_name).ok_or("only apps draw surfaces of their own")?;
        if !self.offers.contains_key(&(owner.clone(), p.id.clone())) {
            return Err(format!("no surface {:?} is offered", p.id));
        }
        let Some(&node) = self.own_surfaces(Some(&owner), &p.id).first() else { return Ok(()) };
        let view = self.surfaces.get_mut(&node).expect("listed");
        view.drawn += 1;
        let (width, height, stride) = (p.width, p.height, p.width.saturating_mul(4));
        let buffers = SurfacePart::Buffers { width, height, stride, count: 1, dmabuf: None };
        view.take(json!(buffers), fds)?;
        let frame = view.take(json!(SurfacePart::Frame { buffer: 0, seq: view.drawn }), Vec::new())?;
        if let surface::Got::Frame { image, .. } = &frame {
            view.drew(image, Instant::now());
        }
        self.show_frame(node, frame);
        Ok(())
    }

    /// The surfaces apps are drawing animations on, each with the id of its frame, for
    /// [`crate::overlay::take`]. None while a window is dragged, which wants the plane.
    pub fn moving_surfaces(&self) -> HashMap<NodeId, u64> {
        if self.wm.dragged().is_some() {
            return HashMap::new();
        }
        let now = Instant::now();
        self.surfaces.iter().filter_map(|(&node, view)| Some((node, view.moving(now)?))).collect()
    }

    /// Tell whoever draws surface node `node` about it: its service, by request
    /// `method`, or its app, by a part saying `event`.
    fn tell_surface(&mut self, node: NodeId, method: &str, params: Value) {
        let Some(view) = self.surfaces.get(&node) else { return };
        if !view.is_own() {
            let (service, params) = (view.service.clone(), view.params(params));
            return self.request(None, &service, method, params);
        }
        let offer = view.app.clone().map(|app| (app, view.session.clone()));
        let Some(&id) = offer.and_then(|o| self.offers.get(&o)) else { return };
        let mut data = params;
        data["kind"] = json!(if method == protocol::surface::method::RESIZE { "size" } else { method });
        self.outbox.push(Out::Part { id, data });
    }

    /// Attach each surface once laid out, and tell its service when its size in
    /// screen pixels changes.
    pub(super) fn size_surfaces(&mut self) {
        // Placing every node on the screen isn't free, and this runs after every
        // layout pass: not at all when there are no surfaces.
        if self.surfaces.is_empty() {
            return;
        }
        let nodes: Vec<NodeId> = self.surfaces.keys().copied().collect();
        let rects = self.scene.screen_rects();
        for node in nodes {
            let Some(&(rect, _)) = rects.get(&node) else { continue };
            // One the app has yet to offer.
            let view = &self.surfaces[&node];
            if view.is_own()
                && !self.offers.keys().any(|(app, id)| view.app.as_ref() == Some(app) && view.session == *id)
            {
                continue;
            }
            // Nothing to draw into yet (a window still opening, a collapsed pane).
            if rect.w < 1.0 || rect.h < 1.0 {
                continue;
            }
            let size = surface::pixels(rect.w, rect.h, self.pixel_scale);
            let view = self.surfaces.get_mut(&node).expect("listed");
            if view.asked == Some(size) {
                continue;
            }
            let first = view.asked.is_none();
            view.asked = Some(size);
            let own = view.is_own();
            let mut params = json!({"width": size.0, "height": size.1, "scale": self.pixel_scale});
            if self.dmabuf && !own {
                params["dmabuf"] = json!(true);
            }
            if first && !own {
                let (service, params) = (view.service.clone(), view.params(params));
                self.outbox.push(Out::AttachSurface { node, service, params });
            } else {
                self.tell_surface(node, protocol::surface::method::RESIZE, params);
            }
        }
    }

    /// Tell each attached surface's service when the surface stops or starts
    /// being seen: when its window is minimized, restored, or on a workspace
    /// switched away from or to (any hidden node above it hides it).
    pub(super) fn show_surfaces(&mut self) {
        if self.surfaces.is_empty() {
            return;
        }
        let nodes: Vec<NodeId> = self.surfaces.keys().copied().collect();
        for node in nodes {
            let visible = !self.hidden_above(node);
            let view = self.surfaces.get_mut(&node).expect("listed");
            // Not attached yet: the service hears once it is.
            if view.asked.is_none() || view.visible == visible {
                continue;
            }
            view.visible = visible;
            self.tell_surface(node, protocol::surface::method::VISIBLE, json!({"visible": visible}));
        }
    }

    /// Whether node `node` or a node it's in is hidden.
    fn hidden_above(&self, node: NodeId) -> bool {
        let mut at = Some(node);
        while let Some(id) = at {
            if self.prop(id, "hidden").and_then(Value::as_bool) == Some(true) {
                return true;
            }
            at = self.scene.parent(id);
        }
        false
    }

    /// A part of surface node `node`'s attachment: new buffers, or a frame to show.
    pub(super) fn surface_part(&mut self, node: NodeId, part: Value, fds: Vec<std::os::fd::OwnedFd>) {
        let Some(view) = self.surfaces.get_mut(&node) else { return };
        match view.take(part, fds) {
            Ok(got) => self.show_frame(node, got),
            Err(e) => log::warn!("surface: {} sent {e}", view.service),
        }
    }

    /// Show what came for surface node `node`.
    fn show_frame(&mut self, node: NodeId, got: surface::Got) {
        let Some(view) = self.surfaces.get_mut(&node) else { return };
        match got {
            surface::Got::Buffers => {}
            surface::Got::Frame { image, buffer, seq } => {
                if view.service == protocol::video::SERVICE {
                    self.video_at = Some(Instant::now());
                }
                let (w, h) = (image.width, image.height);
                let key = format!("surface:{node}:{seq}");
                let old = view.key.replace(key.clone());
                if !view.is_own() {
                    // Copied out: the service may draw into it again. (An app is
                    // told by the answer to its request.)
                    let release = json!({"buffer": buffer, "seq": seq});
                    self.tell_surface(node, protocol::surface::method::RELEASE, release);
                }
                if let Some(old) = old {
                    self.images.remove(&old);
                }
                self.uses += 1;
                self.images.insert(key.clone(), Cached::frame(Some(image), None, (w, h), self.uses));
                if self.scene.node(node).is_some() {
                    self.set(node, json!({"_frame": key, "_iw": w, "_ih": h}));
                }
            }
            surface::Got::Shared { shared, buffer, seq } => {
                let (w, h) = (shared.width, shared.height);
                let key = format!("surface:{node}:{seq}");
                let old = view.key.replace(key.clone());
                // Shown in place: the one shown before goes back once this frame
                // has been drawn and the GPU is done with it.
                if let Some((b, s)) = view.shown.replace((buffer, seq)) {
                    self.replaced.push((node, b, s));
                }
                if let Some(old) = old {
                    self.images.remove(&old);
                }
                self.uses += 1;
                self.images.insert(key.clone(), Cached::frame(None, Some(shared), (w, h), self.uses));
                if self.scene.node(node).is_some() {
                    self.set(node, json!({"_frame": key, "_iw": w, "_ih": h}));
                }
            }
            surface::Got::Clipboard(text) => {
                if !self.say_copied(node, &text) {
                    let app = self.apps.app_of(node).map(str::to_owned);
                    self.copy(Clipboard::text(text), app.as_deref());
                }
            }
        }
    }

    /// Send `event` to whoever draws surface node `node`, if it is a surface.
    pub(super) fn surface_input(&mut self, node: NodeId, event: protocol::surface::SurfaceInput) {
        let Ok(event) = serde_json::to_value(event) else { return };
        self.tell_surface(node, protocol::surface::method::INPUT, json!({"event": event}));
    }

    /// Where the pointer is on surface node `node`, in its pixels.
    pub(super) fn surface_point(&self, node: NodeId) -> Option<(f32, f32)> {
        let rect = self.scene.screen_rects().get(&node)?.0;
        let (x, y) = self.seat.cursor();
        Some(((x - rect.x) * self.pixel_scale, (y - rect.y) * self.pixel_scale))
    }

    /// The surface under the pointer, in the topmost window there.
    pub(super) fn surface_under(&mut self) -> Option<NodeId> {
        // Finding what's under the pointer walks the window's nodes: not worth
        // it with no surface to find.
        if self.surfaces.is_empty() {
            return None;
        }
        let (x, y) = self.seat.cursor();
        let window = self.wm.window_at(&self.scene, x, y)?;
        let root = self.dialog_in(window).unwrap_or(window);
        match self.widget_at(root, x, y) {
            Some((id, NodeKind::Surface, _)) if self.surfaces.contains_key(&id) => Some(id),
            _ => None,
        }
    }

    pub(super) fn surface_button(&mut self, node: NodeId, pressed: bool) {
        let Some((x, y)) = self.surface_point(node) else { return };
        let button = protocol::surface::Button::Left;
        self.surface_input(node, protocol::surface::SurfaceInput::Button { x, y, button, pressed });
    }

    /// The pointer moved: tell the surface it's over (or the one being pressed).
    pub(super) fn surface_motion(&mut self) {
        let Some(node) = self.surface_press.or_else(|| self.surface_under()) else { return };
        let Some((x, y)) = self.surface_point(node) else { return };
        self.surface_input(node, protocol::surface::SurfaceInput::Move { x, y });
    }

    /// Scroll the surface under the pointer, if there is one there.
    pub(super) fn surface_wheel(&mut self, dx: f32, dy: f32) -> bool {
        let Some(node) = self.surface_under() else { return false };
        let Some((x, y)) = self.surface_point(node) else { return false };
        // Our positive dy moves content up (toward the top of a page); the web's
        // positive deltaY goes down the page.
        let (dx, dy) = (-dx * self.pixel_scale, -dy * self.pixel_scale);
        let mods = surface::mods(self.seat.mods());
        self.surface_input(node, protocol::surface::SurfaceInput::Wheel { x, y, dx, dy, mods });
        true
    }

    /// Whether surface node `node` shows a web page, which takes Edit commands.
    pub(super) fn web_surface(&self, node: NodeId) -> bool {
        self.surfaces.get(&node).is_some_and(|v| v.service == protocol::web::SERVICE)
    }

    /// Copy, cut, paste or select all in surface node `node`, as the person
    /// asked: a paste takes the clipboard's text along, so the service needn't
    /// (and can't) read the clipboard.
    pub(super) fn surface_edit(&mut self, node: NodeId, action: protocol::surface::EditAction) {
        // A copy after it was asked for its selection to say is a copy.
        self.asked_page = None;
        let text = (action == protocol::surface::EditAction::Paste).then(|| self.clipboard.text.clone());
        self.surface_input(node, protocol::surface::SurfaceInput::Edit { action, text });
    }

    /// A key went down, or repeated, in focused surface node `node`. It hears of
    /// the release too, whatever has the keyboard by then.
    pub(super) fn surface_key(&mut self, node: NodeId, key: Key, mods: Mods) {
        if !self.surface_keys.contains(&(node, key)) {
            self.surface_keys.push((node, key));
        }
        let (key, mods) = (surface::key_name(key), surface::mods(mods));
        self.surface_input(node, protocol::surface::SurfaceInput::Key { key, pressed: true, mods });
    }

    /// Tell surfaces that the keys down in them that `which` picks were let go.
    pub(super) fn release_surface_keys(&mut self, which: impl Fn(NodeId, Key) -> bool) {
        let mods = surface::mods(self.seat.mods());
        let (gone, down) =
            std::mem::take(&mut self.surface_keys).into_iter().partition(|&(n, k)| which(n, k));
        self.surface_keys = down;
        for (node, key) in gone {
            let key = surface::key_name(key);
            self.surface_input(node, protocol::surface::SurfaceInput::Key { key, pressed: false, mods });
        }
    }

    // --- Terminals ---------------------------------------------------------------

    /// Attach new terminal node `node` to the pty session it names, as its app
    /// (or as the tool's connection an app in development runs on).
    pub(super) fn attach_terminal(&mut self, node: NodeId) {
        let Some(session) = self.prop(node, "pty").and_then(Value::as_str).map(str::to_owned) else { return };
        let props = self.scene.node(node).map(|n| n.props.clone()).unwrap_or_default();
        let font = terminal::font(&self.scene.style(node), &props);
        let cell = self.layout.cell(&font);
        self.set(node, json!({"_cell": [cell.0, cell.1]}));
        let view = terminal::View::new(session, self.apps.owner_of(node));
        let params = view.params(json!({}));
        self.terms.insert(node, view);
        self.outbox.push(Out::Attach { node, params });
    }

    pub(super) fn screen_frame(&mut self, node: NodeId, frame: Value) {
        let Ok(frame) = serde_json::from_value::<protocol::pty::ScreenFrame>(frame) else { return };
        let Some(view) = self.terms.get_mut(&node) else { return };
        view.apply(frame);
        let props = view.props();
        if self.scene.node(node).is_some() {
            self.set(node, props);
        }
    }

    /// Tell each terminal's session how many cells now fit, if that changed.
    pub(super) fn size_terminals(&mut self) {
        if self.terms.is_empty() {
            return;
        }
        let nodes: Vec<NodeId> = self.terms.keys().copied().collect();
        let rects = self.scene.screen_rects();
        for node in nodes {
            let Some(&(rect, _)) = rects.get(&node) else { continue };
            let cell = self.prop(node, "_cell").and_then(Value::as_array).map(|c| {
                let n = |i: usize| c.get(i).and_then(Value::as_f64).unwrap_or(8.0) as f32;
                (n(0), n(1))
            });
            let fits = terminal::fit(rect.w, rect.h, cell.unwrap_or((8.0, 18.0)));
            let view = self.terms.get_mut(&node).expect("listed");
            if view.asked != Some(fits) {
                view.asked = Some(fits);
                let params = view.params(json!({"cols": fits.0, "rows": fits.1}));
                self.request(None, "pty", "resize", params);
            }
        }
    }

    /// Terminal `node`'s cell size, as measured when it attached.
    fn terminal_cell(&self, node: NodeId) -> (f32, f32) {
        let cell = self.prop(node, "_cell").and_then(Value::as_array);
        let n =
            |i: usize, d: f32| cell.and_then(|c| c.get(i)).and_then(Value::as_f64).map_or(d, |v| v as f32);
        (n(0, 8.0), n(1, 18.0))
    }

    /// Select from `anchor` to `caret` in terminal `node`, and show it.
    fn set_terminal_sel(&mut self, node: NodeId, sel: Option<(terminal::Place, terminal::Place)>) {
        let Some(view) = self.terms.get_mut(&node) else { return };
        view.sel = sel;
        let shown = view.sel_prop();
        if self.prop(node, "_sel") != Some(&shown) {
            self.set(node, json!({"_sel": shown}));
        }
    }

    /// A press at (`x`, `y`) on terminal `node`, drawn at `rect`: it takes the
    /// keyboard and starts selecting cells, by words after a double click and
    /// rows after a triple. Shift extends the selection there is.
    pub(super) fn press_terminal(&mut self, node: NodeId, rect: Rect, x: f32, y: f32) {
        self.set_focus(Some(node));
        let cell = self.terminal_cell(node);
        let Some(view) = self.terms.get(&node) else { return };
        let rows = view.rows.len();
        let place = terminal::place_at(x - rect.x, y - rect.y, cell, rows);
        let under = terminal::cell_at(x - rect.x, y - rect.y, cell, rows);
        let now = Instant::now();
        let count = match self.term_click {
            Some((n, at, count, when))
                if n == node && at == under && now.duration_since(when) < DOUBLE_CLICK =>
            {
                count % 3 + 1
            }
            _ => 1,
        };
        self.term_click = Some((node, under, count, now));
        let origin = match count {
            2 => view.word_at(under),
            3 => view.line_at(under.0),
            _ => match view.sel {
                Some((anchor, _)) if self.seat.mods().shift => {
                    self.set_terminal_sel(node, Some((anchor, place)));
                    self.drag = Some(Drag::Cells { node, origin: (anchor, anchor), words: 0 });
                    return;
                }
                _ => (place, place),
            },
        };
        self.set_terminal_sel(node, Some(origin));
        self.drag = Some(Drag::Cells { node, origin, words: count - 1 });
    }

    /// The pointer moved to (`x`, `y`) while selecting cells in terminal
    /// `node` from `origin`, by cells (`words` 0), words (1) or rows (2).
    pub(super) fn drag_terminal(
        &mut self,
        node: NodeId,
        x: f32,
        y: f32,
        origin: (terminal::Place, terminal::Place),
        words: u8,
    ) {
        let Some(rect) = self.scene.screen_rects().get(&node).map(|r| r.0) else { return };
        let (x, y) = self.local(node, x, y);
        let cell = self.terminal_cell(node);
        let Some(view) = self.terms.get(&node) else { return };
        let rows = view.rows.len();
        let place = terminal::place_at(x - rect.x, y - rect.y, cell, rows);
        let under = terminal::cell_at(x - rect.x, y - rect.y, cell, rows);
        let (a, b) = match words {
            1 => view.word_at(under),
            2 => view.line_at(under.0),
            _ => (place, place),
        };
        let sel = if a < origin.0 { (origin.1, a) } else { (origin.0, b.max(origin.1)) };
        self.term_click = None;
        self.set_terminal_sel(node, Some(sel));
    }

    /// Copy, paste or select all in terminal node `node`. False for what a
    /// terminal doesn't do.
    pub(super) fn terminal_edit(&mut self, node: NodeId, cmd: EditCmd) -> bool {
        let Some(view) = self.terms.get(&node) else { return false };
        match cmd {
            EditCmd::Copy => {
                let text = view.selected_text();
                if !text.is_empty() {
                    let app = self.apps.app_of(node).map(str::to_owned);
                    self.copy(protocol::Clipboard::text(text), app.as_deref());
                }
            }
            EditCmd::Paste => {
                let data = view.paste(&self.clipboard.text);
                self.terminal_write(node, data);
            }
            EditCmd::SelectAll => {
                let all = view.everything();
                self.set_terminal_sel(node, Some(all));
            }
            EditCmd::Undo | EditCmd::Redo | EditCmd::Cut | EditCmd::Speak => return false,
        }
        true
    }

    /// Key `key` typed into terminal node `node`: bytes for its shell.
    pub(super) fn terminal_key(&mut self, node: NodeId, key: Key, mods: Mods) {
        let Some(view) = self.terms.get(&node) else { return };
        if let Some(data) = terminal::key_bytes(key, mods, view.app_cursor) {
            self.terminal_write(node, data);
        }
    }

    /// Send `data` to terminal node `node`'s shell.
    fn terminal_write(&mut self, node: NodeId, data: String) {
        let Some(view) = self.terms.get(&node) else { return };
        if data.is_empty() {
            return;
        }
        let params = view.params(json!({"data": data}));
        self.request(None, "pty", "write", params);
        // Typing drops the selection.
        self.set_terminal_sel(node, None);
    }
}
