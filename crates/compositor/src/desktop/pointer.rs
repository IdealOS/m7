//! The pointer: presses, releases, hover, the cursor's shape, dragging windows and nodes, and the wheel.

use super::*;
use crate::canvas::View;

/// How much Ctrl+scroll zooms a canvas per logical px scrolled: a wheel step
/// in or out is about a tenth.
const CTRL_ZOOM: f32 = 0.0025;

impl Desktop {
    /// Apply one input. Returns what the backend should act on, and what to send.
    pub fn input(&mut self, input: Input) -> (Effect, Vec<Out>) {
        self.pointer_used(&input);
        self.relayout();
        // Media keys go to audiod whatever else is going on, a prompt included:
        // they answer nothing and touch no window.
        if let Input::Media(key) = input {
            self.media_key(key);
            return (Effect::default(), self.drain());
        }
        if let Input::Keyboard { device } = input {
            self.typing_on(device);
            return (Effect::default(), self.drain());
        }
        // Nor is a key let go: whatever it held ends.
        if let Input::KeyUp { key } = input {
            self.key_up(key);
            return (Effect::default(), self.drain());
        }
        if input == Input::KeysUp {
            self.keys_up();
            return (Effect::default(), self.drain());
        }
        // A held action's key repeating.
        if matches!(input, Input::Key { key, .. } if self.holds(key)) {
            return (Effect::default(), self.drain());
        }
        // Asleep, the input that wakes the display goes nowhere else (see crate::sleep).
        match self.sleep.judge(&input, Instant::now()) {
            sleep::Verdict::Handle => {}
            verdict => {
                if verdict == sleep::Verdict::Wake {
                    log::info!("desktop: awake");
                    self.scene.mark_dirty();
                    // The release of a press that woke it lands nowhere either.
                    if matches!(input, Input::Button { pressed: true }) {
                        self.swallow_release = true;
                    }
                }
                // The seat still follows the modifier keys, so none seems held after.
                if let Input::Modifiers(_) = input {
                    self.seat.handle(input, &mut self.scene, &mut self.wm);
                }
                return (Effect::default(), self.drain());
            }
        }
        // The seat follows the modifier keys whatever's showing.
        if let Input::Modifiers(_) = input {
            let effect = self.seat.handle(input, &mut self.scene, &mut self.wm);
            self.end_holds_without_mods();
            // What's dragged goes by them at once, not when the pointer next moves.
            if matches!(self.drag, Some(Drag::Canvas(_) | Drag::Track { .. })) {
                self.motion();
            }
            return (effect, self.drain());
        }
        if !self.prompts.is_empty() {
            return (self.prompt_input(input), self.drain());
        }
        if self.choosing.is_some() {
            return (self.choosing_input(input), self.drain());
        }
        // A key or a press is the user asking for something: an app may bring
        // its window forward just after (see `raise_window`).
        if matches!(input, Input::Key { .. } | Input::Button { pressed: true }) {
            self.last_asked = Some(Instant::now());
        }
        self.note_asked(&input);
        let effect = match input {
            Input::Key { key, mods } => self.key(key, mods),
            Input::Scroll { dx, dy } => {
                let (dx, dy) = (dx * self.scroll_speed, dy * self.scroll_speed);
                let (dx, dy) = if self.reverse_scroll { (-dx, -dy) } else { (dx, dy) };
                if !self.surface_wheel(dx, dy) {
                    let canvas = self.wheel(dx, dy);
                    // The rows moved under a pointer that didn't. Not looked for
                    // when a canvas without a table moved: finding what's under
                    // the pointer walks all its children several times, most of
                    // a pan's input time with thousands of them.
                    if self.menu.is_none()
                        && self.drag.is_none()
                        && canvas.is_none_or(|c| self.holds_table(c))
                    {
                        let (x, y) = self.seat.cursor();
                        let over = self.over(x, y);
                        self.hover_row(over);
                    }
                }
                Effect::default()
            }
            Input::Pinch { scale } => {
                self.pinch(scale);
                Effect::default()
            }
            Input::Button { pressed: true } => self.press(),
            Input::Button { pressed: false } => self.release(),
            Input::Secondary { pressed: true } => self.secondary_press(),
            // Held, moved and let go over an item of the menu it opened: that's the choice.
            Input::Secondary { pressed: false } if matches!(self.drag, Some(Drag::Menu { .. })) => {
                self.release()
            }
            Input::Secondary { pressed: false } => Effect::default(),
            Input::Motion { .. } | Input::MotionTo { .. } => {
                let effect = self.seat.handle(input, &mut self.scene, &mut self.wm);
                self.watch_shaking(Instant::now());
                self.motion();
                self.hover();
                self.inspect_hover();
                self.surface_motion();
                effect
            }
            Input::Modifiers(_) => Effect::default(), // handled above
            Input::PadButton { device, code } => self.pad_pressed(device, code),
            Input::KeyUp { .. } | Input::KeysUp => Effect::default(), // handled above
            Input::Keyboard { .. } => Effect::default(),              // handled above
            Input::Media(_) => Effect::default(),                     // handled above
        };
        (effect, self.drain())
    }

    /// Fill in shader node `spec`'s pictures (those its app may see), its clock
    /// with `animate: true`, and, for an effect that reads `lab`, the pointer
    /// over `rect` and the last click on it. Whether it wants drawing every frame.
    /// Blob `hash`'s decoded pixels, if `app` may see them.
    pub(super) fn pixels_for(
        &self,
        app: Option<&str>,
        hash: &str,
    ) -> Option<std::sync::Arc<crate::image::Image>> {
        let ok = self.blob_ok.contains(&(app.map(str::to_owned), hash.to_owned()));
        self.images.get(hash).filter(|_| ok).and_then(|c| c.image.clone())
    }

    pub(super) fn fill_shader(
        &mut self,
        spec: &mut crate::shader::ShaderSpec,
        rect: Rect,
        cursor: (f32, f32),
        now: Instant,
    ) -> bool {
        let app = self.apps.app_of(spec.node).map(str::to_owned);
        spec.source_px = self.pixels_for(app.as_deref(), &spec.source);
        spec.backdrop_px = spec.backdrop.as_deref().and_then(|b| self.pixels_for(app.as_deref(), b));
        let animate =
            self.prop(spec.node, "animate") == Some(&Value::Bool(true)) && !self.scene.reduce_motion();
        if animate {
            spec.seconds = match self.held_time {
                Some((_, seconds)) => seconds,
                None => now.duration_since(self.shader_epoch).as_secs_f32() % 3600.0,
            };
        }
        if !spec.code.contains("lab.") || rect.w <= 0.0 || rect.h <= 0.0 {
            return animate;
        }
        if let Some((at, when)) = self.last_press
            && rect.contains(at.0, at.1)
            && self.shader_clicks.get(&spec.node).is_none_or(|c| c.1 < when)
        {
            self.shader_clicks.insert(spec.node, (at, when));
        }
        let uv = |(x, y): (f32, f32)| [(x - rect.x) / rect.w, (y - rect.y) / rect.h];
        let [mx, my] = uv(cursor);
        let since = self.shader_clicks.get(&spec.node).map(|(at, when)| (uv(*at), now.duration_since(*when)));
        let secs = since.map_or(SHADER_CLICK.as_secs_f32(), |(_, d)| d.as_secs_f32());
        let [cx, cy] = since.map_or([0.5, 0.5], |(c, _)| c);
        spec.mouse = [mx, my, 0.0, secs];
        spec.click = [cx, cy, 0.0, 0.0];
        animate || rect.contains(cursor.0, cursor.1) || since.is_some()
    }

    pub(super) fn press(&mut self) -> Effect {
        let (x, y) = self.seat.cursor();
        self.last_press = Some(((x, y), Instant::now()));
        // Nodes still waiting where they were dropped go to their places first.
        self.settle();
        // Settings stops waiting for keys, and the click does what it does.
        self.end_capture(None);
        // A press anywhere puts the shortcut sheet away, and does nothing else.
        if self.hide_shortcuts() {
            self.swallow_release = true;
            return Effect::default();
        }
        // Picking for the inspector: a click on an app's node picks it, and the
        // app never hears it. Anywhere else (a title bar, the desktop) works as
        // usual, so windows can still be moved out of the way.
        if self.picking.is_some()
            && let Some(picked) = self.pick_at(x, y)
        {
            self.end_pick(Some(picked), true);
            self.swallow_release = true;
            return Effect::default();
        }
        // A press off the list of emoji goes to what it's on, as well.
        if !self.menu_contains(x, y) {
            self.close_emoji();
        }
        if self.menu.is_some() {
            self.menu_press(x, y);
            return Effect::default();
        }
        // A press anywhere but on the floating window shown puts it away, and
        // goes on to whatever it's on.
        self.hide_floating_unless_at(x, y);
        if let Some(action) = shell::press(&self.scene, x, y) {
            match action {
                shell::Action::Launcher => {
                    self.list_apps(None);
                }
                shell::Action::Workspace(n) => self.switch_workspace(n),
                // One thing at a time: what else there is, it then says.
                shell::Action::StopSharing if self.recording() => self.stop_recording(),
                shell::Action::StopSharing => {
                    self.stop_control();
                    self.stop_sharing(None);
                }
                shell::Action::Backup => {
                    let url = json!({"url": "settings:backup"});
                    self.request(None, "session", protocol::session::method::OPEN_URL, url);
                }
                shell::Action::Storage => {
                    let url = json!({"url": "settings:storage"});
                    self.request(None, "session", protocol::session::method::OPEN_URL, url);
                }
                shell::Action::Permissions => {
                    let url = json!({"url": "settings:permissions"});
                    self.request(None, "session", protocol::session::method::OPEN_URL, url);
                }
                shell::Action::Battery => self.open_app(crate::battery::APP),
                shell::Action::Restore(frame) => self.restore(frame),
                shell::Action::Media(media::Action::Open) => self.open_app(media::MUSIC_APP),
                shell::Action::Media(action) => {
                    if let Some((method, params)) = media::request_for(action) {
                        self.request(None, protocol::audio::SERVICE, method, params);
                    }
                }
            }
            return Effect::default();
        }
        // An app window's edges and corners resize it, just outside it included.
        if let Some((frame, edges)) = self.edge_at(x, y)
            && let Some(win) = self.apps.window_of(frame)
            && let Some(size) = self.apps.size_of(win)
            && let Some(r) = self.scene.local_rect(frame)
        {
            self.scene.raise(frame);
            self.restack();
            self.drag = Some(Drag::Resize {
                window: win,
                frame,
                edges,
                from: (x, y),
                size,
                pos: (r.x, r.y),
                last: None,
                told: None,
            });
            return Effect::default();
        }
        let Some(window) = self.wm.window_at(&self.scene, x, y) else {
            self.set_focus(None);
            return Effect::default();
        };
        self.scene.raise(window);
        self.restack();
        let dialog = self.dialog_in(window);
        // With a dialog open, only its own nodes and the frame's buttons take presses.
        let allowed: Option<HashSet<NodeId>> = dialog.map(|d| {
            let mut ids: HashSet<NodeId> = self.scene.paint_order(d).into_iter().map(|(id, ..)| id).collect();
            if let Some(win) = self.apps.window_of(window) {
                ids.extend(self.apps.frame_buttons(win));
            }
            ids
        });
        let allow = |id: NodeId| allowed.as_ref().is_none_or(|ids| ids.contains(&id));
        let root = dialog.unwrap_or(window);
        // A table's header: a divider resizes its column; a sortable column's
        // title sorts by it, once let go.
        if let Some((list, hit)) = self.header_at(root, x, y) {
            let p = &self.scene.node(list).expect("found").props;
            let columns = table::columns(p);
            match hit {
                table::Hit::Divider(col) => {
                    let view = self.scene.screen_rects().get(&list).map_or(0.0, |r| r.0.w);
                    let width = table::content_width(p, view);
                    self.drag = Some(Drag::Column { list, col, from: x, start: columns, width });
                }
                table::Hit::Title(col) if columns.get(col).is_some_and(|c| c.sortable) => {
                    self.set(list, json!({"_header_pressed": col}));
                    self.drag = Some(Drag::Header { list, col });
                }
                table::Hit::Title(_) => {}
            }
            return Effect::default();
        }
        // A canvas with the hand tool moves under the pointer, whatever's on it.
        if let Some(canvas) = self.panning_at(root, x, y) {
            self.drag = Some(Drag::Pan { canvas, window, last: self.local(canvas, x, y) });
            return Effect::default();
        }
        // A canvas being edited takes presses on what's on it.
        if let Some(canvas) = self.editing_at(root, x, y).filter(|_| !self.touch) {
            self.press_canvas(canvas, x, y);
            return Effect::default();
        }
        if let Some(node) = self.apps.track_at(&self.scene, window, x, y, allow) {
            self.set_focus(Some(node));
            let at = self.track(node, "start", None);
            self.drag = Some(Drag::Track { node, at });
            return Effect::default();
        }
        if self.apps.press_where(&mut self.scene, window, x, y, allow) {
            if let Some(n) = self.apps_pressed_node(window, x, y)
                && self.apps.owns(n)
            {
                self.set_focus(Some(n));
            }
            // A button in a reorderable list's row clicks if let go where it is,
            // and drags the row if moved first; so does a node that can be dragged.
            self.drag = self
                .reorder_at(root, x, y)
                .map(|(list, row, reorder)| Drag::Reorder(Reorder::new(list, row, (x, y), reorder)))
                .or_else(|| {
                    let n = self.apps_pressed_node(window, x, y)?;
                    node_drag::key(self.prop(n, "drag")).map(|_| Drag::Nodes(NodeDrag::new(n, (x, y))))
                });
            return Effect::default();
        }
        let widget = self.widget_at(root, x, y);
        // A row of a selectable list (anywhere but a control in it): the press
        // selects it, or a second quick one activates it. A reorderable list's
        // row can then be dragged, and a drag-out list's selection. A press
        // inside a selection of several rows that can be dragged leaves it be
        // until the button comes up, so the drag takes all of it.
        if matches!(widget, None | Some((_, NodeKind::Scroll | NodeKind::Vlist, _)))
            && let Some((list, row)) = self.selectable_at(root, x, y)
        {
            self.set_focus(Some(list));
            let draggable = if self.touch { None } else { self.reorder_at(root, x, y) };
            let deferred = draggable.is_some() && row.is_some_and(|r| self.keeps_selection(list, r));
            if !deferred {
                self.press_row(list, row);
            }
            if self.touch {
                self.drag = Some(Drag::Scroll { node: list, last: y, velocity: 0.0 });
            } else if let Some((l, r, reorder)) = draggable {
                self.drag = Some(Drag::Reorder(Reorder { deferred, ..Reorder::new(l, r, (x, y), reorder) }));
            }
            return Effect::default();
        }
        // Anywhere else in a reorderable list's row that isn't a control holds the
        // row, to drag it (a finger scrolls the list instead).
        if matches!(widget, None | Some((_, NodeKind::Scroll | NodeKind::Vlist, _)))
            && !self.touch
            && let Some((list, row, reorder)) = self.reorder_at(root, x, y)
        {
            self.set_focus(None);
            self.drag = Some(Drag::Reorder(Reorder::new(list, row, (x, y), reorder)));
            return Effect::default();
        }
        // A label that selects (`selectable: true`), where nothing else is.
        if matches!(widget, None | Some((_, NodeKind::Scroll | NodeKind::Vlist, _)))
            && let Some(label) = self.selectable_label_at(root, x, y)
            && let Some(rect) = self.scene.screen_rects().get(&label).map(|r| r.0)
        {
            let (x, y) = self.local(label, x, y);
            self.press_read(label, rect, x, y, None);
            return Effect::default();
        }
        if let Some((node, kind, rect)) = widget {
            // Where the press is in the widget's own coordinates, which its rect
            // is in (they differ inside a turned group or a canvas).
            let (x, y) = self.local(node, x, y);
            match kind {
                NodeKind::Checkbox | NodeKind::Toggle => {
                    self.set_focus(Some(node));
                    self.toggle(node);
                }
                NodeKind::Slider => {
                    self.set_focus(Some(node));
                    self.drag = Some(Drag::Slider(node));
                    self.slide_to(node, rect, x);
                }
                NodeKind::Select => {
                    self.set_focus(Some(node));
                    self.open_select(node, rect);
                    self.drag = Some(Drag::Menu { from: (x, y) });
                }
                NodeKind::Menu => {
                    self.set_focus(Some(node));
                    self.open_actions(node, rect);
                    self.drag = Some(Drag::Menu { from: (x, y) });
                }
                NodeKind::Terminal => self.press_terminal(node, rect, x, y),
                NodeKind::Html => {
                    self.html_press_outside(node, rect, x, y);
                    // Text selects, from a press anywhere; a link pressed and let
                    // go without moving is followed.
                    let link = self.html_link_at(node, rect, x, y);
                    if let Some(src) = self.html_large_at(node, rect, x, y).filter(|_| link.is_none()) {
                        // A large picture's Load button: the app fetches it.
                        let reply = self.apps.event(node, "load_image", Some(json!({"src": src})));
                        self.send(reply);
                    } else {
                        self.press_read(node, rect, x, y, link);
                    }
                }
                NodeKind::Surface => {
                    self.set_focus(Some(node));
                    self.surface_press = Some(node);
                    self.surface_button(node, true);
                }
                NodeKind::TextField | NodeKind::TextArea => {
                    if self.scrubs(node) {
                        // Dragged, its number changes; a click edits it, once let go.
                        let text = self.text_value(node);
                        self.drag = Some(Drag::Scrub(Scrub { node, from: (x, y), text, active: false }));
                        return Effect::default();
                    }
                    if self.on_show_button(node, rect, x, y) {
                        self.press_show_button(node);
                        return Effect::default();
                    }
                    if let Some(edge) = self.table_edge(node, rect, x, y) {
                        self.drag = Some(Drag::TableEdge { node, edge, from: x, moved: false });
                        return Effect::default();
                    }
                    if let Some(at) = self.task_at(node, rect, x, y) {
                        self.press_task(node, at);
                        return Effect::default();
                    }
                    // A document's link opens on purpose: a plain click puts the caret there.
                    if self.command_held(self.seat.mods())
                        && let Some(address) = self.document_link(node, rect, x, y)
                    {
                        self.event(node, "link", json!(address));
                        return Effect::default();
                    }
                    let (unit, origin) = self.press_text(node, rect, x, y);
                    self.drag = Some(Drag::Text { node, unit, origin });
                }
                NodeKind::Split => self.drag = Some(Drag::Split(node)),
                NodeKind::Vlist
                    if table::x_thumb(
                        rect,
                        &self.scene.node(node).expect("exists").props,
                        self.scene.table_metrics(node),
                    )
                    .is_some_and(|t| y >= t.y + t.h + 2.0 - self.scene.table_metrics(node).zone()) =>
                {
                    // A table's sideways thumb: drag it, or jump there from the track.
                    let t = table::x_thumb(
                        rect,
                        &self.scene.node(node).expect("exists").props,
                        self.scene.table_metrics(node),
                    )
                    .expect("checked");
                    let grab = if (t.x..t.x + t.w).contains(&x) { x - t.x } else { t.w / 2.0 };
                    self.set(node, json!({"_thumb_x": "active"}));
                    self.drag = Some(Drag::ThumbX { node, grab });
                    self.motion();
                }
                NodeKind::Scroll | NodeKind::Vlist => {
                    self.coasting.retain(|(n, _)| *n != node);
                    // A list the keyboard scrolls takes the keys once clicked.
                    if self.scroll_keys(node) {
                        self.set_focus(Some(node));
                    }
                    let p = &self.scene.node(node).expect("exists").props;
                    let m = self.scene.table_metrics(node);
                    if x >= rect.x + rect.w - m.zone()
                        && let Some(t) = crate::draw::scroll_thumb(rect, p, m)
                    {
                        // On the thumb, drag it; on the track beside it, jump there first.
                        let grab = if (t.y..t.y + t.h).contains(&y) { y - t.y } else { t.h / 2.0 };
                        self.set(node, json!({"_thumb": "active"}));
                        self.thumb = Some(node);
                        self.drag = Some(Drag::Thumb { node, grab });
                        self.motion();
                    } else if self.touch {
                        // A finger drags content; a mouse selects and drags things instead.
                        self.drag = Some(Drag::Scroll { node, last: y, velocity: 0.0 });
                    }
                }
                _ => {}
            }
            return Effect::default();
        }
        if dialog.is_some()
            && y > self.scene.local_rect(window).map_or(0.0, |r| r.y + wm::title_height(&self.scene, window))
        {
            // Clicks outside an open dialog's panel do nothing.
            return Effect::default();
        }
        self.set_focus(None);
        // Pressing an app window's title bar starts dragging it: it shows pressed.
        if let Some(win) = self.title_at(window, x, y) {
            self.set_title(win, "pressed", json!(true));
            self.pressed_title = Some(win);
        }
        self.seat.handle(Input::Button { pressed: true }, &mut self.scene, &mut self.wm)
    }

    /// The node `Apps` just marked pressed (for focus), found the same way it did.
    pub(super) fn apps_pressed_node(&self, window: NodeId, x: f32, y: f32) -> Option<NodeId> {
        self.scene.hit(window, x, y, |id| {
            self.scene.node(id).and_then(|n| n.props.get("pressed")).and_then(Value::as_bool) == Some(true)
        })
    }

    /// Tell the app of `node`, which is held, where the pointer is on it, in its
    /// own coordinates (past its edges too, for one dragged off it), unless it
    /// heard `last` already. It hears which modifiers are held too. Returns what
    /// it was told.
    pub(super) fn track(&mut self, node: NodeId, phase: &str, last: Option<Tracked>) -> Tracked {
        let (x, y) = self.seat.cursor();
        let (x, y) = self.local(node, x, y);
        let Some(r) = self.scene.screen_rects().get(&node).map(|r| r.0) else {
            return last.unwrap_or_default();
        };
        let (at, mods) = ((x - r.x, y - r.y), self.pointer_mods());
        if last != Some((at, mods)) {
            let mut value = json!({"phase": phase, "x": at.0, "y": at.1, "w": r.w, "h": r.h});
            for name in mods.names() {
                value[name] = json!(true);
            }
            self.event(node, "track", value);
        }
        (at, mods)
    }

    pub(super) fn release(&mut self) -> Effect {
        if std::mem::take(&mut self.swallow_release) {
            return Effect::default();
        }
        if let Some(node) = self.surface_press.take() {
            self.surface_button(node, false);
            return Effect::default();
        }
        let (x, y) = self.seat.cursor();
        if let Some(win) = self.pressed_title.take() {
            self.set_title(win, "pressed", Value::Null);
        }
        if matches!(self.drag, Some(Drag::Nodes(_)))
            && let Some(Drag::Nodes(d)) = self.drag.take()
            && d.active()
        {
            self.drop_nodes(d, x, y);
            return Effect::default();
        }
        if let Some(Drag::Canvas(d)) = self.drag.take_if(|d| matches!(d, Drag::Canvas(_))) {
            self.drop_canvas(*d);
            return Effect::default();
        }
        if let Some(Drag::Reorder(r)) = self.drag {
            self.drag = None;
            if r.active {
                self.drop_row(r);
                return Effect::default();
            }
            // Never moved: a click, on the row's button if it was on one, or
            // inside a selection the press left as it was: now just that row.
            if r.deferred {
                self.press_row(r.list, Some(r.from));
            }
        }
        if self.apps.pressing() {
            let command = self.command_held(self.seat.mods()).then_some("mod");
            let held: Vec<&str> = command.into_iter().chain(self.pointer_mods().names()).collect();
            let reply = self.apps.release(&mut self.scene, x, y, &held);
            self.send(reply);
            if let Some(window) = self.apps.take_close() {
                self.ask_to_close(window, false);
            }
            if let Some(frame) = self.apps.take_minimize().and_then(|w| self.apps.frame_of(w)) {
                self.minimize(frame);
            }
            if let Some(window) = self.apps.take_maximize() {
                self.toggle_maximize(window);
            }
            if let Some(window) = self.apps.take_app_menu() {
                self.open_app_menu(window);
            }
            return Effect::default();
        }
        match self.drag.take() {
            Some(Drag::Scroll { node, velocity, .. }) => {
                if velocity.abs() > 60.0 {
                    self.coasting.push((node, velocity));
                }
                Effect::default()
            }
            Some(Drag::Resize { last, .. }) => {
                // The app hears the final size once, at the end of the drag.
                self.send(last);
                self.hover();
                Effect::default()
            }
            Some(Drag::Thumb { node, .. }) => {
                if self.scene.node(node).is_some() {
                    self.set(node, json!({"_thumb": Value::Null}));
                }
                self.thumb = None;
                self.hover();
                Effect::default()
            }
            Some(Drag::ThumbX { node, .. }) => {
                if self.scene.node(node).is_some() {
                    self.set(node, json!({"_thumb_x": Value::Null}));
                }
                self.hover();
                Effect::default()
            }
            Some(Drag::TableEdge { node, edge, from, moved }) => {
                if moved && self.scene.node(node).is_some() {
                    let zoom = self.layout.flow(node).map_or(1.0, |f| f.zoom());
                    let columns = edge.moved((self.local(node, x, y).0 - from) / zoom);
                    self.event(node, "table", json!({"table": &*edge.table, "columns": columns}));
                }
                self.hover();
                Effect::default()
            }
            Some(Drag::Column { list, .. }) => {
                // The app hears the new widths once, at the end of the drag.
                if let Some(w) = self.prop(list, "_widths").cloned().filter(Value::is_object) {
                    self.event(list, "columns", w);
                }
                self.hover();
                Effect::default()
            }
            Some(Drag::Header { list, col }) => {
                if self.scene.node(list).is_some() {
                    self.set(list, json!({"_header_pressed": Value::Null}));
                    let rect = self.scene.screen_rects().get(&list).map(|r| r.0);
                    let p = &self.scene.node(list).expect("checked").props;
                    let over =
                        rect.and_then(|r| table::header_hit(p, r, self.scene.table_metrics(list), x, y));
                    if over == Some(table::Hit::Title(col))
                        && let Some(c) = table::columns(p).get(col)
                    {
                        let key = c.key.clone();
                        self.event(list, "sort", json!(key));
                    }
                }
                Effect::default()
            }
            Some(Drag::ReadText { node, link: Some(i), .. }) => {
                // A link clicked, not dragged: follow it.
                if self.scene.node(node).is_some() {
                    self.follow_link(node, i);
                }
                Effect::default()
            }
            Some(Drag::ReadText { node, link: None, .. }) => {
                // The selection is made: tell a page's app what it is.
                self.tell_selection(node);
                Effect::default()
            }
            Some(Drag::Track { node, .. }) => {
                self.track(node, "end", None);
                self.hover();
                Effect::default()
            }
            Some(Drag::Scrub(s)) => {
                // Never moved: a click, to edit it.
                if !s.active
                    && let Some(rect) = self.scene.screen_rects().get(&s.node).map(|r| r.0)
                {
                    self.press_text(s.node, rect, s.from.0, s.from.1);
                }
                self.hover();
                Effect::default()
            }
            Some(Drag::Menu { from }) => {
                // Held, dragged and let go over an item: that's the choice. A plain
                // click leaves the list open for another click to choose.
                let moved = (x - from.0).abs().max((y - from.1).abs()) > DRAG_TO_CHOOSE;
                if self.menu.as_ref().is_some_and(|m| m.pie.is_some()) {
                    self.pie_release(from, x, y);
                    return Effect::default();
                }
                if moved && self.menu_contains(x, y) {
                    self.menu_press(x, y);
                }
                Effect::default()
            }
            Some(_) => Effect::default(),
            None => {
                let effect =
                    self.seat.handle(Input::Button { pressed: false }, &mut self.scene, &mut self.wm);
                // A desktop widget's app keeps where it was put.
                if let Some(frame) = effect.dropped.filter(|&f| self.apps.is_widget(f)) {
                    let reply = self.apps.widget_moved(&self.scene, frame);
                    self.send(reply);
                }
                effect
            }
        }
    }

    /// Mark the selectable table's row under the pointer (`_hover_row`), on a
    /// control or text in it too, and the last one not.
    fn hover_row(&mut self, over: Over) {
        let (x, y) = self.seat.cursor();
        let at = matches!(over, Over::Nothing | Over::Control(_) | Over::Text | Over::Number)
            .then(|| self.wm.window_at(&self.scene, x, y))
            .flatten()
            .and_then(|window| {
                let root = self.dialog_in(window).unwrap_or(window);
                self.selectable_at(root, x, y)
            })
            .and_then(|(list, row)| Some((list, row?)))
            .filter(|&(list, _)| self.scene.node(list).is_some_and(|n| table::is_table(&n.props)));
        let list = at.map(|(list, _)| list);
        if list != self.hovered_table
            && let Some(old) = self.hovered_table.take()
            && self.scene.node(old).is_some()
        {
            self.set(old, json!({"_hover_row": Value::Null}));
        }
        self.hovered_table = list;
        if let Some((list, row)) = at
            && self.prop(list, "_hover_row").and_then(Value::as_u64) != Some(row as u64)
        {
            self.set(list, json!({"_hover_row": row}));
        }
    }

    /// Mark the control under the pointer as hovered (`_hover`), and the last one
    /// not. While something is dragged, the hover stays where it was.
    pub(super) fn hover(&mut self) {
        if self.drag.as_ref().is_some_and(|d| !matches!(d, Drag::Menu { .. })) {
            return;
        }
        let (x, y) = self.seat.cursor();
        // With a menu or a select's list open, the item under the pointer is the
        // highlighted one (the highlight glides there).
        if self.menu.is_some() {
            self.menu_hover(x, y);
            return;
        }
        let over = self.over(x, y);
        self.cursor = match over {
            Over::Edge(e) => e.cursor(),
            Over::Divider(_, true) => Shape::ResizeNs,
            Over::Divider(_, false) | Over::Column(_) | Over::Number => Shape::ResizeEw,
            Over::Text => Shape::Text,
            Over::Editing(shape) => shape,
            Over::Link => Shape::Link,
            _ => Shape::Arrow,
        };
        // A control or a divider: `_hover`.
        let node = match over {
            Over::Control(n) | Over::Divider(n, _) => Some(n),
            _ => None,
        };
        if node != self.hovered {
            if let Some(old) = self.hovered.take()
                && self.scene.node(old).is_some()
            {
                self.set(old, json!({"_hover": Value::Null}));
            }
            if let Some(new) = node {
                self.set(new, json!({"_hover": true}));
            }
            self.hovered = node;
        }
        self.hover_row(over);
        self.tell_hover(over);
        // A title bar.
        let title = match over {
            Over::Title(w) => Some(w),
            _ => None,
        };
        if title != self.hovered_title {
            if let Some(old) = self.hovered_title.take() {
                self.set_title(old, "_hover", Value::Null);
            }
            if let Some(new) = title {
                self.set_title(new, "_hover", json!(true));
            }
            self.hovered_title = title;
        }
        // A scroll view's thumb.
        let thumb = match over {
            Over::Thumb(n) => Some(n),
            _ => None,
        };
        if thumb != self.thumb {
            if let Some(old) = self.thumb.take()
                && self.scene.node(old).is_some()
            {
                self.set(old, json!({"_thumb": Value::Null}));
            }
            if let Some(new) = thumb {
                self.set(new, json!({"_thumb": "hover"}));
            }
            self.thumb = thumb;
        }
    }

    /// Whether Caps Lock is to be another Control key (`input.caps_lock_is_control`),
    /// which the KMS backend follows as it reads keys.
    pub fn caps_lock_control(&self) -> bool {
        self.caps_lock_control
    }

    /// Whether tapping a touchpad clicks (`input.tap_to_click`), which the KMS backend
    /// sets on each touchpad.
    pub fn tap_to_click(&self) -> bool {
        self.tap_to_click
    }

    /// How long a key is held before it repeats, and how many times a second
    /// (`input.key_repeat_delay`, `input.key_repeat_rate`), which the KMS
    /// backend follows as it repeats keys.
    pub fn key_repeat(&self) -> (std::time::Duration, f32) {
        self.key_repeat
    }

    /// How a mouse moves the pointer (`input.pointer_speed`,
    /// `input.pointer_acceleration`), which the KMS backend sets on each device.
    pub fn pointer_motion(&self) -> crate::input::PointerMotion {
        self.pointer_motion
    }

    /// The window the keyboard types into: the topmost. A key stops repeating
    /// when this changes.
    pub fn key_window(&self) -> Option<protocol::NodeId> {
        self.top_window()
    }

    /// The pointer image to show now.
    /// What the pointer is holding with a button down, if anything: a window by its
    /// title bar (`"move"`) or edge (`"resize"`), a slider, a divider, a scroll
    /// view's content or thumb, text being selected, and so on. Whatever it holds
    /// follows the pointer only as frames are drawn, so the KMS backend moves the
    /// cursor with the frames meanwhile ([`crate::follow`]), and logs each drag.
    pub fn holding(&self) -> Option<&'static str> {
        if self.wm.is_dragging() {
            return Some("move");
        }
        Some(match self.drag.as_ref()? {
            Drag::Slider(_) => "slider",
            Drag::Track { .. } => "track",
            Drag::Scrub(_) => "number",
            Drag::Text { .. } | Drag::Cells { .. } | Drag::ReadText { .. } => "select",
            Drag::Split(_) => "split",
            Drag::Scroll { .. } => "scroll",
            Drag::Resize { .. } => "resize",
            Drag::Thumb { .. } | Drag::ThumbX { .. } => "scrollbar",
            Drag::Menu { .. } => "menu",
            Drag::Reorder(_) => "reorder",
            Drag::Nodes(_) => "drag",
            Drag::Canvas(_) => "edit",
            Drag::Pan { .. } => "pan",
            Drag::Column { .. } | Drag::TableEdge { .. } => "column",
            Drag::Header { .. } => "header",
        })
    }

    pub fn cursor_shape(&self) -> Shape {
        if self.pointer_away || self.pointer_resting() {
            return Shape::Away;
        }
        if self.choosing.is_some() {
            return Shape::Cross;
        }
        match &self.drag {
            Some(Drag::Resize { edges, .. }) => edges.cursor(),
            Some(Drag::Column { .. } | Drag::TableEdge { .. } | Drag::Scrub(_)) => Shape::ResizeEw,
            Some(Drag::Pan { .. }) => Shape::Hand,
            Some(Drag::Text { .. } | Drag::ReadText { link: None, .. }) => Shape::Text,
            Some(Drag::Split(n)) => {
                if self.prop(*n, "vertical").and_then(Value::as_bool) == Some(true) {
                    Shape::ResizeNs
                } else {
                    Shape::ResizeEw
                }
            }
            _ => self.cursor,
        }
    }

    /// Tell apps listening for it (`hover`) that the pointer came onto one of
    /// their nodes, or left it: only the topmost such node under it has it.
    fn tell_hover(&mut self, over: Over) {
        let (x, y) = self.seat.cursor();
        let at = (!matches!(over, Over::Edge(_)))
            .then(|| self.wm.window_at(&self.scene, x, y))
            .flatten()
            .and_then(|window| {
                let root = self.dialog_in(window).unwrap_or(window);
                self.scene.hit(root, x, y, |id| self.apps.listens_for_hover(id))
            });
        if at == self.hover_heard {
            return;
        }
        if let Some(old) = std::mem::replace(&mut self.hover_heard, at)
            && self.scene.node(old).is_some()
        {
            self.event(old, "hover", json!(false));
        }
        if let Some(new) = at {
            self.event(new, "hover", json!(true));
        }
    }

    /// What's under the pointer at (`x`, `y`), for hover states and the cursor.
    pub(super) fn over(&mut self, x: f32, y: f32) -> Over {
        let control = |s: &Self, id: NodeId| {
            matches!(
                s.kind(id),
                Some(
                    NodeKind::Button
                        | NodeKind::Checkbox
                        | NodeKind::Toggle
                        | NodeKind::Select
                        | NodeKind::Menu
                        | NodeKind::Slider
                )
            )
        };
        if let Some((_, edges)) = self.edge_at(x, y) {
            return Over::Edge(edges);
        }
        let Some(window) = self.wm.window_at(&self.scene, x, y) else {
            let bar = self.scene.screen_rects().get(&TOP_BAR).map(|r| r.0);
            if bar.is_some_and(|r| r.contains(x, y))
                && let Some(n) = self.scene.hit(TOP_BAR, x, y, |id| control(self, id))
            {
                return Over::Control(n);
            }
            return Over::Nothing;
        };
        let root = self.dialog_in(window).unwrap_or(window);
        if self.panning_at(root, x, y).is_some() {
            return Over::Editing(Shape::Hand);
        }
        if let Some(canvas) = self.editing_at(root, x, y).filter(|_| !self.touch) {
            return Over::Editing(self.canvas_cursor(canvas, x, y));
        }
        if let Some(n) = self.scene.hit(window, x, y, |id| control(self, id)) {
            return Over::Control(n);
        }
        for (id, rect, clip, _) in self.scene.paint_order_at(root, x, y).into_iter().rev() {
            if !rect.intersect(&clip).contains(x, y) {
                continue;
            }
            let p = &self.scene.node(id).expect("in the scene").props;
            match self.kind(id) {
                Some(NodeKind::Split) => {
                    let at = num(p, "_divider", -1.0);
                    let vertical = p.get("vertical").and_then(Value::as_bool) == Some(true);
                    let (pos, start) = if vertical { (y, rect.y) } else { (x, rect.x) };
                    if at >= 0.0 && pos >= start + at - 2.0 && pos <= start + at + DIVIDER + 2.0 {
                        return Over::Divider(id, vertical);
                    }
                }
                Some(NodeKind::TextArea) if self.table_edge(id, rect, x, y).is_some() => {
                    return Over::Column(id);
                }
                Some(NodeKind::TextField) if self.on_show_button(id, rect, x, y) => {
                    return Over::Control(id);
                }
                Some(NodeKind::TextArea) if self.task_at(id, rect, x, y).is_some() => {
                    return Over::Control(id);
                }
                Some(NodeKind::Vlist)
                    if matches!(
                        table::header_hit(p, rect, self.scene.table_metrics(id), x, y),
                        Some(table::Hit::Divider(_))
                    ) =>
                {
                    return Over::Column(id);
                }
                Some(NodeKind::Scroll | NodeKind::Vlist)
                    if x >= rect.x + rect.w - self.scene.table_metrics(id).zone() =>
                {
                    if let Some(t) = crate::draw::scroll_thumb(rect, p, self.scene.table_metrics(id))
                        && (t.y..t.y + t.h).contains(&y)
                    {
                        return Over::Thumb(id);
                    }
                }
                _ => {}
            }
        }
        if self.over_link(root, x, y) {
            return Over::Link;
        }
        if self.over_text(root, x, y) {
            let field = self.scene.hit(root, x, y, |id| self.kind(id) == Some(NodeKind::TextField));
            return if field.is_some_and(|n| self.scrubs(n)) { Over::Number } else { Over::Text };
        }
        match self.title_at(window, x, y) {
            Some(w) => Over::Title(w),
            None => Over::Nothing,
        }
    }

    /// The app window whose edge or corner the pointer at (`x`, `y`) would resize,
    /// and which edges: the topmost window whose resize zone holds the point. A
    /// window above it there covers it; a maximized window doesn't resize.
    pub(super) fn edge_at(&self, x: f32, y: f32) -> Option<(NodeId, Edges)> {
        for &frame in self.scene.top_level().iter().rev() {
            if !wm::is_window(&self.scene, frame) {
                continue;
            }
            let Some(r) = self.scene.local_rect(frame) else { continue };
            if !r.expand(EDGE_OUT).contains(x, y) {
                continue;
            }
            let win = self.apps.window_of(frame)?;
            if self.apps.is_maximized(win)
                || self.apps.fills_screen(win)
                || self.apps.is_floating(frame)
                || self.apps.is_widget(frame)
            {
                return None;
            }
            // Distances inside the frame from each edge (negative: outside it).
            let (l, rt, t, b) = (x - r.x, r.x + r.w - x, y - r.y, r.y + r.h - y);
            let side = |d: f32| d < EDGE_IN;
            let corner = |d: f32| d < CORNER;
            let e = Edges {
                left: side(l) || (corner(l) && (side(t) || side(b))),
                right: side(rt) || (corner(rt) && (side(t) || side(b))),
                top: side(t) || (corner(t) && (side(l) || side(rt))),
                bottom: side(b) || (corner(b) && (side(l) || side(rt))),
            };
            return (e.left || e.right || e.top || e.bottom).then_some((frame, e));
        }
        None
    }

    /// The app window whose title bar is at (`x`, `y`) in frame `frame`.
    pub(super) fn title_at(&self, frame: NodeId, x: f32, y: f32) -> Option<u64> {
        let win = self.apps.window_of(frame)?;
        let r = self.scene.local_rect(frame)?;
        (r.contains(x, y) && y < r.y + wm::title_height(&self.scene, frame)).then_some(win)
    }

    /// Set prop `key` on app window `window`'s title bar parts.
    /// Draw every window's title bar as a candy cane, or not, and new ones too.
    pub(super) fn set_candy_cane(&mut self, on: bool) {
        if self.apps.candy_cane == on {
            return;
        }
        self.apps.candy_cane = on;
        let class = crate::apps::titlebar_class(on);
        let windows: Vec<u64> = self.apps.windows().collect();
        for w in windows {
            let Some([bar, _]) = self.apps.title_parts(w) else { continue };
            if self.scene.node(bar).is_some() {
                self.set(bar, json!({ "class": class }));
            }
            if let Some(back) = self.apps.title_back(w).filter(|&b| self.scene.node(b).is_some()) {
                self.set(back, json!({ "hidden": !on }));
            }
        }
    }

    /// Make title bars as tall as the system sheet says: `.titlebar`'s `height`
    /// (or `.candy-titlebar`'s, while they're candy canes), or where it has none,
    /// as tall as the title's font (`.window-title`, see
    /// [`crate::apps::title_bar_height`]). Both are the same for every window, so
    /// they come from the sheet, not a window, and a window opens at the right
    /// height. A changed font measures every title again, for the candy-cane
    /// backings.
    pub(super) fn fit_title_bars(&mut self) {
        let size = self.scene.sheet_style(NodeKind::Text, "window-title").font.size;
        let line = crate::apps::title_line(size);
        let bar = crate::apps::titlebar_class(self.apps.candy_cane);
        let height = match self.scene.sheet_style(NodeKind::Rect, bar).height {
            // Never shorter than the title.
            Some(h) => h.round().max(line + 2.0).min(120.0),
            None => crate::apps::title_bar_height(size),
        };
        if (height, line) == (self.apps.title_bar(), self.apps.title_line()) {
            return;
        }
        for reply in self.apps.set_title_bar(&mut self.scene, height, line) {
            self.send(Some(reply));
        }
        let windows: Vec<u64> = self.apps.windows().collect();
        for window in windows {
            self.measure_title(window);
        }
    }

    /// Fit the backing behind window `window`'s title (shown with candy-cane title
    /// bars) to the title's text, measured in the font it's drawn in.
    pub(super) fn measure_title(&mut self, window: u64) {
        let Some([_, title]) = self.apps.title_parts(window) else { return };
        let text = self.prop(title, "text").and_then(Value::as_str).unwrap_or_default().to_owned();
        let font = self.font_of(title);
        let width = if text.is_empty() { 0.0 } else { self.layout.text_width(&text, &font) };
        self.apps.set_title_width(&mut self.scene, window, width);
    }

    pub(super) fn set_title(&mut self, window: u64, key: &str, value: Value) {
        let Some(parts) = self.apps.title_parts(window) else { return };
        for part in parts {
            if self.scene.node(part).is_some() {
                self.set(part, json!({ key: value.clone() }));
            }
        }
    }

    /// Mark window `window`'s surface active (`_active`), or not (`null`).
    fn set_surface(&mut self, window: u64, value: Value) {
        if let Some(bg) = self.apps.surface(window)
            && self.scene.node(bg).is_some()
        {
            self.set(bg, json!({ "_active": value }));
        }
    }

    /// A `screenshot` request, checked: what to show of the screen and where to write
    /// it, and whether it may be read back from the display. Apps may not ask.
    pub(super) fn shot(
        &mut self,
        id: u64,
        from: Option<&Sender>,
        params: Value,
        fd: Option<std::os::fd::OwnedFd>,
    ) -> Result<(Shot, bool), BusError> {
        let refuse = |code: &str, message: &str| BusError { code: code.into(), message: message.into() };
        if matches!(from, Some(Sender::App { .. })) {
            return Err(refuse(code::PERMISSION_DENIED, "apps can't take screenshots"));
        }
        let p: protocol::scene::ScreenshotParams = serde_json::from_value(params)
            .map_err(|e| refuse(code::BAD_REQUEST, &format!("bad params: {e}")))?;
        let fd = fd.ok_or_else(|| refuse(code::BAD_REQUEST, "send a file descriptor to write the PNG to"))?;
        let crop = self.screenshot_rect(p.app.as_deref())?;
        let place = self.shot_places.take().ok_or_else(|| {
            refuse(code::LIMIT_EXCEEDED, "too many screenshots are still being written; try again shortly")
        })?;
        Ok((Shot { crop, to: shots::To::Tool { id, fd }, _place: place }, !p.drawn))
    }

    /// The backend reads screenshots back from the display: [`Desktop::take_shots`]
    /// has them until [`Desktop::finish_shot`].
    pub fn set_captures(&mut self, on: bool) {
        self.captures = on;
    }

    /// session can start the device again: the Apps menu has Restart.
    pub fn set_restarts(&mut self, on: bool) {
        self.restarts = on;
    }

    /// The machine can suspend: Sleep in the Apps menu does that, and so does closing
    /// the lid, unless it's plugged in and the desktop is on an `external` screen.
    pub fn set_suspends(&mut self, external: bool) {
        let mut lid = crate::lid::Lid::default();
        lid.set_external(external);
        // Until sysmond says otherwise, so it doesn't sleep on a guess.
        lid.set_plugged_in(true, Instant::now());
        self.lid = Some(lid);
    }

    /// Screenshots waiting for the backend.
    pub fn take_shots(&mut self) -> Vec<Shot> {
        std::mem::take(&mut self.shots)
    }

    /// What `screenshot` crops to, in logical pixels: none for the whole screen,
    /// or app `app`'s frontmost window with 16 pixels around it, kept on screen.
    pub(super) fn screenshot_rect(&mut self, app: Option<&str>) -> Result<Option<Rect>, BusError> {
        let Some(app) = app else { return Ok(None) };
        let not_found = || BusError { code: "not_found".into(), message: format!("{app} has no window") };
        let frame = self.apps.frame_of_app(app).ok_or_else(not_found)?;
        let (r, _) = *self.scene.screen_rects().get(&frame).ok_or_else(not_found)?;
        let (sw, sh) = self.seat.bounds();
        let (x0, y0) = ((r.x - 16.0).max(0.0), (r.y - 16.0).max(0.0));
        let (x1, y1) = ((r.x + r.w + 16.0).min(sw), (r.y + r.h + 16.0).min(sh));
        Ok(Some(Rect { x: x0, y: y0, w: (x1 - x0).max(1.0), h: (y1 - y0).max(1.0) }))
    }

    /// Show which app window is active (the frontmost): its title bar and its
    /// surface (`.window`, so its shadow) are `:focus`.
    pub(super) fn mark_active(&mut self) {
        let active = self.top_window().and_then(|f| self.apps.window_of(f));
        if active == self.active_window {
            return;
        }
        if let Some(old) = self.active_window.take() {
            self.set_title(old, "_active", Value::Null);
            self.set_surface(old, Value::Null);
        }
        if let Some(new) = active {
            self.set_title(new, "_active", json!(true));
            self.set_surface(new, json!(true));
        }
        self.active_window = active;
    }

    pub(super) fn motion(&mut self) {
        let (x, y) = self.seat.cursor();
        let Some(drag) = self.drag.take() else { return };
        let rects = |s: &Self, n: NodeId| s.scene.screen_rects().get(&n).map(|r| r.0);
        self.drag = Some(match drag {
            Drag::Slider(n) => {
                if let Some(r) = rects(self, n) {
                    let (x, _) = self.local(n, x, y);
                    self.slide_to(n, r, x);
                }
                Drag::Slider(n)
            }
            Drag::Track { node, at } => Drag::Track { node, at: self.track(node, "move", Some(at)) },
            Drag::Pan { canvas, window, last } => {
                let at = self.local(canvas, x, y);
                if let Some(r) = rects(self, canvas) {
                    self.move_canvas(canvas, r, |v| v.panned(last.0 - at.0, last.1 - at.1));
                }
                Drag::Pan { canvas, window, last: at }
            }
            Drag::Scrub(mut s) => {
                let (x, _) = self.local(s.node, x, y);
                let to = self.scene.node(s.node).and_then(|n| s.drag(&n.props, x));
                if let Some(to) = to {
                    self.scrub_to(s.node, &to);
                }
                Drag::Scrub(s)
            }
            Drag::Text { node, unit, origin } => {
                if let Some(r) = rects(self, node) {
                    let (x, y) = self.local(node, x, y);
                    self.drag_text(node, r, x, y, unit, origin);
                }
                Drag::Text { node, unit, origin }
            }
            Drag::Cells { node, origin, words } => {
                self.drag_terminal(node, x, y, origin, words);
                Drag::Cells { node, origin, words }
            }
            Drag::ReadText { node, link, from, unit, origin } => {
                // Off a link far enough, a press on it selects instead.
                let link = link.filter(|_| !Self::left_link(from, x, y));
                if link.is_none() {
                    self.drag_read(node, x, y, unit, origin);
                }
                Drag::ReadText { node, link, from, unit, origin }
            }
            Drag::Split(n) => {
                if let Some(r) = rects(self, n) {
                    let (x, y) = self.local(n, x, y);
                    let vertical = self.prop(n, "vertical").and_then(Value::as_bool) == Some(true);
                    let ratio = if vertical { (y - r.y) / r.h } else { (x - r.x) / r.w };
                    let ratio = (ratio * 1000.0).round() / 1000.0;
                    let ratio = ratio.clamp(0.1, 0.9);
                    self.set(n, json!({"ratio": ratio}));
                    self.event(n, "change", json!(ratio));
                }
                Drag::Split(n)
            }
            Drag::Scroll { node, last, .. } => {
                let dy = last - y;
                self.scroll_by(node, dy);
                Drag::Scroll { node, last: y, velocity: dy * 60.0 }
            }
            Drag::Resize { window, frame, edges, from, size, pos, last, told } => {
                let (dx, dy) = (x - from.0, y - from.1);
                let grow = |near: bool, far: bool, d: f32| {
                    if far {
                        d
                    } else if near {
                        -d
                    } else {
                        0.0
                    }
                };
                let w = (size.0 as f32 + grow(edges.left, edges.right, dx)).max(0.0) as u32;
                let mut h = (size.1 as f32 + grow(edges.top, edges.bottom, dy)).max(0.0);
                if edges.top {
                    // Its top edge stops at the top menu.
                    h = h.min(size.1 as f32 + (pos.1 - BAR_HEIGHT).max(0.0));
                }
                let h = h as u32;
                let mut last = self.apps.resize(&mut self.scene, window, w, h).or(last);
                let mut told = told;
                let now = Instant::now();
                if last.is_some() && told.is_none_or(|t| now.saturating_duration_since(t) >= LIVE_RESIZE) {
                    self.send(last.take());
                    told = Some(now);
                }
                // The left and top edges move the window by what it actually grew,
                // so its other edges stay put even at the smallest size.
                if (edges.left || edges.top)
                    && let Some((aw, ah)) = self.apps.size_of(window)
                {
                    let nx = if edges.left { pos.0 + size.0 as f32 - aw as f32 } else { pos.0 };
                    let ny = if edges.top { pos.1 + size.1 as f32 - ah as f32 } else { pos.1 };
                    self.set(frame, json!({"x": nx, "y": ny}));
                }
                Drag::Resize { window, frame, edges, from, size, pos, last, told }
            }
            Drag::Thumb { node, grab } => {
                if let Some(r) = rects(self, node) {
                    let p = &self.scene.node(node).expect("exists").props;
                    let m = self.scene.table_metrics(node);
                    let (view, content) = crate::draw::scroll_geometry(r, p, m);
                    if let Some(t) = crate::draw::scroll_thumb(r, p, m)
                        && view.h > t.h
                    {
                        let at = ((y - grab - view.y) / (view.h - t.h)).clamp(0.0, 1.0) * (content - view.h);
                        let now = num(p, "_scroll", 0.0);
                        self.scroll_by(node, at - now);
                    }
                }
                Drag::Thumb { node, grab }
            }
            Drag::Menu { from } => {
                self.drag = Some(Drag::Menu { from });
                self.hover();
                return;
            }
            Drag::ThumbX { node, grab } => {
                if let Some(r) = rects(self, node) {
                    let p = &self.scene.node(node).expect("has a rect").props;
                    let m = self.scene.table_metrics(node);
                    let (view, extent) = (table::body(r, p, m), table::scroll_x_extent(p, r.w));
                    if let Some(t) = table::x_thumb(r, p, m)
                        && view.w > t.w
                    {
                        let to = ((x - grab - view.x) / (view.w - t.w)).clamp(0.0, 1.0) * extent;
                        let now = table::scroll_x(p, r);
                        self.scroll_x_by(node, to - now);
                    }
                }
                Drag::ThumbX { node, grab }
            }
            Drag::TableEdge { node, edge, from, mut moved } => {
                if self.scene.node(node).is_some() {
                    let by = self.local(node, x, y).0 - from;
                    moved = moved || by != 0.0;
                    if moved {
                        self.move_table_edge(node, &edge, Some(by));
                    }
                }
                Drag::TableEdge { node, edge, from, moved }
            }
            Drag::Column { list, col, from, start, width } => {
                if self.scene.node(list).is_some() {
                    let widths = table::resized(&start, width, col, x - from);
                    self.set(list, json!({"_widths": widths}));
                }
                Drag::Column { list, col, from, start, width }
            }
            Drag::Header { list, col } => {
                // Shown pressed only while the pointer's still on its title.
                if let Some(r) = rects(self, list) {
                    let p = &self.scene.node(list).expect("has a rect").props;
                    let on = table::header_hit(p, r, self.scene.table_metrics(list), x, y)
                        == Some(table::Hit::Title(col));
                    let shown = if on { json!(col) } else { Value::Null };
                    if self.prop(list, "_header_pressed") != Some(&shown) {
                        self.set(list, json!({"_header_pressed": shown}));
                    }
                }
                Drag::Header { list, col }
            }
            Drag::Reorder(mut r) => {
                if !r.active && r.starts_at(x, y) {
                    // A drag, not a click: the button pressed lets go unclicked,
                    // and loses the focus it took (its row will show another song).
                    // A list keeps its own focus.
                    r.active = true;
                    self.apps.cancel_press(&mut self.scene);
                    if self.focus != Some(r.list) {
                        self.set_focus(None);
                    }
                }
                if r.active { Drag::Reorder(self.track_reorder(r)) } else { Drag::Reorder(r) }
            }
            Drag::Nodes(mut d) => {
                if !d.active() && d.starts_at(x, y) {
                    // A drag, not a click: the node lets go unclicked.
                    self.apps.cancel_press(&mut self.scene);
                    self.settle();
                    d.moving = self.lift(d.node);
                }
                for m in &d.moving {
                    let (nx, ny) = d.place(m, x, y);
                    self.scene.override_props(m.node, props(json!({"x": nx, "y": ny})));
                }
                Drag::Nodes(d)
            }
            Drag::Canvas(d) => match self.drag_canvas(*d, x, y) {
                Some(d) => Drag::Canvas(Box::new(d)),
                None => return,
            },
        });
    }

    /// Pick up node `node` and the nodes that go with it (see `node_drag`): raise
    /// them above their siblings, and stop their transitions, so they follow the
    /// pointer exactly. Their own places and stacking are kept for the drop.
    pub(super) fn lift(&mut self, node: NodeId) -> Vec<Moving> {
        let Some((group, rank)) = node_drag::key(self.prop(node, "drag")) else { return Vec::new() };
        let group = group.to_owned();
        let Some(window) = self.top_window() else { return Vec::new() };
        let order = self.scene.paint_order(window);
        let nodes = order
            .iter()
            .filter(|(id, ..)| self.apps.owns(*id))
            .map(|(id, ..)| (*id, self.scene.node(*id).and_then(|n| n.props.get("drag"))));
        let ids = node_drag::group_of(nodes, &group, rank);
        let mut moving = Vec::new();
        for id in ids {
            let Some(parent) = self.scene.parent(id) else { continue };
            let Some(index) = self.scene.node(parent).and_then(|p| p.children.iter().position(|&c| c == id))
            else {
                continue;
            };
            let p = &self.scene.node(id).expect("has a parent").props;
            moving.push(Moving { node: id, x: num(p, "x", 0.0), y: num(p, "y", 0.0), parent, index });
        }
        for m in &moving {
            self.scene.override_props(m.node, props(json!({"transition": {}})));
            self.scene.apply(SceneOp::Insert { parent: m.parent, child: m.node, index: usize::MAX });
        }
        moving
    }

    /// Put dragged nodes back among their siblings where they were.
    pub(super) fn restack_lifted(&mut self, moving: &[Moving]) {
        let mut by_index: Vec<&Moving> = moving.iter().collect();
        by_index.sort_by_key(|m| m.index);
        for m in by_index {
            if self.scene.node(m.node).is_some() && self.scene.parent(m.node) == Some(m.parent) {
                self.scene.apply(SceneOp::Insert { parent: m.parent, child: m.node, index: m.index });
            }
        }
    }

    /// Let go of dragged nodes at (`x`, `y`): the pressed node's app hears where
    /// they were dropped, and they wait there for its answer (see [`Settling`]).
    pub(super) fn drop_nodes(&mut self, d: NodeDrag, x: f32, y: f32) {
        let dragged: HashSet<NodeId> = d.moving.iter().map(|m| m.node).collect();
        let target = self.drop_target_under(x, y, &dragged);
        self.restack_lifted(&d.moving);
        let Some((window, _)) = self.apps.app_node(d.node) else {
            return self.put_down(dragged.into_iter().collect());
        };
        let reply = self.apps.event(d.node, "drag_drop", Some(json!({"target": target})));
        self.send(reply);
        let nodes = d.moving.iter().map(|m| m.node).collect();
        let until = Instant::now() + SETTLE;
        self.settling = Some(Settling { window, nodes, until, agree: false, stand_ins: Vec::new() });
        self.hover();
    }

    /// Escape, or a dragged node went away: the nodes slide back where they were.
    pub(super) fn cancel_node_drag(&mut self) {
        if matches!(self.drag, Some(Drag::Nodes(_)))
            && let Some(Drag::Nodes(d)) = self.drag.take()
        {
            self.restack_lifted(&d.moving);
            self.put_down(d.moving.iter().map(|m| m.node).collect());
        }
    }

    /// The `drop_target` named by the topmost of the top window's nodes under
    /// (`x`, `y`) that has one (or is inside one), leaving out `dragged` nodes.
    pub(super) fn drop_target_under(&self, x: f32, y: f32, dragged: &HashSet<NodeId>) -> Option<String> {
        let window = self.top_window()?;
        let root = self.dialog_in(window).unwrap_or(window);
        let within_dragged = |mut n: NodeId| loop {
            if dragged.contains(&n) {
                return true;
            }
            match self.scene.parent(n) {
                Some(p) if n != root => n = p,
                _ => return false,
            }
        };
        self.scene.paint_order(root).into_iter().rev().find_map(|(id, rect, clip)| {
            if !self.apps.owns(id) || !rect.intersect(&clip).contains(x, y) || within_dragged(id) {
                return None;
            }
            let mut n = id;
            loop {
                if let Some(t) = self.prop(n, "drop_target").and_then(Value::as_str) {
                    return Some(t.to_owned());
                }
                match self.scene.parent(n) {
                    Some(p) if n != root => n = p,
                    _ => return None,
                }
            }
        })
    }

    /// Dropped nodes go to their own places again: the ones their app gave them
    /// since, or the ones they had. Their transitions come back first, so they
    /// slide there from where they are.
    pub(super) fn put_down(&mut self, nodes: Vec<NodeId>) {
        for n in nodes {
            self.scene.reset_overrides(n, &["transition".to_owned()]);
            self.scene.reset_overrides(n, &crate::objects::PROPS.map(str::to_owned));
        }
    }

    /// Dropped nodes waiting for their app's answer stop waiting.
    pub(super) fn settle(&mut self) {
        let Some(mut s) = self.settling.take() else { return };
        if s.stand_ins.is_empty() {
            self.put_down(s.nodes);
        } else {
            self.end_copy(s.nodes, &mut s.stand_ins);
        }
    }

    /// Whether a table is among `id`'s descendants.
    pub(super) fn holds_table(&self, id: NodeId) -> bool {
        let mut todo = self.scene.node(id).map(|n| n.children.clone()).unwrap_or_default();
        while let Some(n) = todo.pop() {
            let Some(node) = self.scene.node(n) else { continue };
            if table::is_table(&node.props) {
                return true;
            }
            todo.extend_from_slice(&node.children);
        }
        false
    }

    /// Scroll whatever scrolls under the pointer, in the topmost window there.
    /// Returns the canvas it panned or zoomed, if that's what it did.
    pub(super) fn wheel(&mut self, dx: f32, dy: f32) -> Option<NodeId> {
        // Shift turns a mouse wheel sideways; a trackpad scrolls sideways itself.
        let (dx, dy) = if self.seat.mods().shift && dx == 0.0 { (dy, 0.0) } else { (dx, dy) };
        let (x, y) = self.seat.cursor();
        let window = self.wm.window_at(&self.scene, x, y)?;
        let root = self.dialog_in(window).unwrap_or(window);
        let (sx, sy) = (x, y);
        for (id, rect, clip, xf) in self.scene.paint_order_through(root).into_iter().rev() {
            // In its own coordinates: a scroll view in a canvas, say.
            let (x, y) = super::focus::untransformed(&xf, sx, sy);
            if !rect.intersect(&clip).contains(x, y) {
                continue;
            }
            // A canvas pans, or with Ctrl or Command zooms, as far as it goes.
            if self.kind(id) == Some(NodeKind::Canvas) && self.scene.on_document(id).is_none() {
                if self.command_held(self.seat.mods()) {
                    self.zoom_canvas(id, rect, (-dy * CTRL_ZOOM).exp(), x, y);
                } else {
                    self.move_canvas(id, rect, |v| v.panned(dx, dy));
                }
                return Some(id);
            }
            if dx.abs() > dy.abs() && self.scroll_x_extent(id) > 0.0 {
                self.scroll_x_by(id, dx);
                return None;
            }
            if dy != 0.0
                && matches!(self.kind(id), Some(NodeKind::Scroll | NodeKind::Vlist | NodeKind::TextArea))
                && self.scroll_extent(id) > 0.0
            {
                self.scroll_by(id, dy);
                return None;
            }
        }
        None
    }

    /// Zoom the canvas under the pointer by `scale`, about the pointer.
    fn pinch(&mut self, scale: f32) {
        if !(scale.is_finite() && scale > 0.0) {
            return;
        }
        let (x, y) = self.seat.cursor();
        let Some(window) = self.wm.window_at(&self.scene, x, y) else { return };
        let root = self.dialog_in(window).unwrap_or(window);
        let found =
            self.scene.paint_order_through(root).into_iter().rev().find_map(|(id, rect, clip, xf)| {
                let (x, y) = super::focus::untransformed(&xf, x, y);
                (rect.intersect(&clip).contains(x, y)
                    && self.kind(id) == Some(NodeKind::Canvas)
                    && self.scene.on_document(id).is_none())
                .then_some((id, rect, x, y))
            });
        if let Some((id, rect, x, y)) = found {
            self.zoom_canvas(id, rect, scale, x, y);
        }
    }

    /// Zoom canvas `id`, drawn at `rect`, by `factor` about (`x`, `y`) on screen.
    pub(super) fn zoom_canvas(&mut self, id: NodeId, rect: Rect, factor: f32, x: f32, y: f32) {
        let p = self.scene.node(id).map(|n| n.props.clone()).unwrap_or_default();
        self.move_canvas(id, rect, |v| v.zoomed(factor, x - rect.x, y - rect.y, &p));
        // Zooming until it settles: see `Desktop::zooming`.
        if self.zooming.insert(id, Instant::now()).is_none() {
            self.set(id, json!({"_zooming": 1}));
        }
    }

    /// Canvases whose zoom hasn't changed for [`ZOOM_SETTLES`] stop zooming, so
    /// their pictures are drawn sharp at their new zoom.
    pub(super) fn settle_zooms(&mut self, now: Instant) {
        let done: Vec<NodeId> = self
            .zooming
            .iter()
            .filter(|(_, t)| {
                let still = now.saturating_duration_since(**t);
                still >= ZOOM_SETTLES && (!self.soft || still >= ZOOM_GIVES_UP)
            })
            .map(|(id, _)| *id)
            .collect();
        for id in done {
            self.zooming.remove(&id);
            if self.scene.node(id).is_some() {
                self.set(id, json!({"_zooming": 0}));
            }
        }
    }

    /// Draw canvases that have stopped being zoomed again while they're soft: each
    /// frame draws more of them sharp.
    pub(super) fn sharpen_zooms(&mut self, now: Instant) {
        if !self.soft {
            return;
        }
        let stopped: Vec<NodeId> = self
            .zooming
            .iter()
            .filter(|(_, t)| now.saturating_duration_since(**t) >= ZOOM_STOPS)
            .map(|(id, _)| *id)
            .collect();
        for id in stopped {
            let frame = self.scene.node(id).and_then(|n| n.props.get("_zooming")).and_then(Value::as_u64);
            if let Some(n) = frame {
                self.set(id, json!({"_zooming": n + 1}));
            }
        }
    }

    /// Let go of a canvas being panned once its `pan` is off, it's gone, or its
    /// window isn't on top.
    pub(super) fn end_lapsed_pan(&mut self) {
        let Some(&Drag::Pan { canvas, window, .. }) = self.drag.as_ref() else { return };
        if !self.pans(canvas) || self.top_window() != Some(window) {
            self.drag = None;
            self.hover();
        }
    }

    /// Move canvas `id`'s view with `to`, unless it shows a page, and tell its app.
    pub(super) fn move_canvas(&mut self, id: NodeId, rect: Rect, to: impl FnOnce(View) -> View) {
        let Some(p) = self.scene.node(id).map(|n| &n.props) else { return };
        if crate::canvas::page(p).is_some() {
            return;
        }
        let now = crate::canvas::view(p, rect.w, rect.h);
        let next = crate::canvas::within_bounds(to(now), p, rect.w, rect.h);
        if next == now {
            return;
        }
        self.show_view(id, next);
        for (other, v) in self.linked_views(id, next) {
            self.show_view(other, v);
        }
    }

    /// Move canvas `id`'s view as little as shows `[x, y, w, h]` of its document: of
    /// something larger than it, the start.
    pub(super) fn reveal_on_canvas(&mut self, id: NodeId, of: &Value) {
        let Some(rect) = self.scene.layout_rect(id).or_else(|| self.scene.local_rect(id)) else { return };
        let n = |i: usize| of.get(i).and_then(Value::as_f64).map(|n| n as f32);
        let (Some(x), Some(y), Some(w), Some(h)) = (n(0), n(1), n(2), n(3)) else { return };
        let keep = |at: f32, from: f32, size: f32, shown: f32| at.max(from + size - shown).min(from);
        self.move_canvas(id, rect, |v| View {
            x: keep(v.x, x, w, rect.w / v.zoom),
            y: keep(v.y, y, h, rect.h / v.zoom),
            ..v
        });
    }

    /// Have canvas `id` look at `v`, and tell its app.
    fn show_view(&mut self, id: NodeId, v: View) {
        let value = v.to_value();
        self.set(id, json!({"_view": value.clone()}));
        self.apps.reported(id, value.clone());
        self.event(id, "view", value);
    }

    /// The canvases that move with `id`, which now looks at `v`, and where each looks
    /// then: those in its window with its `link_x` go sideways with it, and those with
    /// its `link_y` up and down. Either way they zoom with it.
    fn linked_views(&self, id: NodeId, v: View) -> Vec<(NodeId, View)> {
        let link = |n: NodeId, k: &str| self.prop(n, k).and_then(Value::as_str);
        let (x, y) = (link(id, "link_x"), link(id, "link_y"));
        if x.is_none() && y.is_none() {
            return Vec::new();
        }
        let mut root = id;
        while let Some(p) = self.scene.parent(root).filter(|&p| p != ROOT) {
            root = p;
        }
        let mut left = vec![root];
        let mut found = Vec::new();
        while let Some(n) = left.pop() {
            let Some(node) = self.scene.node(n) else { continue };
            if node.kind != NodeKind::Canvas {
                left.extend(&node.children);
                continue;
            }
            // What's on a canvas isn't looked through: a grid's cells are many.
            let (with_x, with_y) =
                (x.is_some() && link(n, "link_x") == x, y.is_some() && link(n, "link_y") == y);
            if n == id || !(with_x || with_y) {
                continue;
            }
            let Some(rect) = self.scene.layout_rect(n).or_else(|| self.scene.local_rect(n)) else { continue };
            let was = crate::canvas::view(&node.props, rect.w, rect.h);
            let to = View {
                x: if with_x { v.x } else { was.x },
                y: if with_y { v.y } else { was.y },
                zoom: v.zoom,
            };
            let to = crate::canvas::within_bounds(to, &node.props, rect.w, rect.h);
            if to != was {
                found.push((n, to));
            }
        }
        found
    }
}
