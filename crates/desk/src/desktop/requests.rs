//! Requests from the bus: the compositor's methods, the inspector, and forgetting apps that went away.

use super::*;

impl Desktop {
    /// Handle one request, cancel, or answer from the bus.
    pub fn call(&mut self, call: Call) -> Vec<Out> {
        self.relayout();
        match call {
            Call::Cancel { id } if self.prompts.iter().any(|a| a.given_up() == Some(id)) => {
                // permd gave up waiting (it timed out), or printd (or the app that asked it went).
                self.withdraw_prompt(|a| a.given_up() == Some(id));
            }
            Call::Cancel { id } if self.sharing.cancel(id) || self.end_control(id) => {}
            Call::Grants(table) => self.take_grants(table),
            Call::Screenshot { id, from, params, fd } => match self.shot(id, from.as_ref(), params, fd) {
                Ok((shot, true)) if self.captures => self.shots.push(shot),
                Ok((shot, _)) => self.finish_shot(shot, None),
                Err(e) => self.outbox.push(Out::Respond { id, result: Err(e) }),
            },
            Call::Theme { dark } => {
                log::info!("desktop: {} theme", if dark { "dark" } else { "light" });
                self.scene.set_dark(dark);
            }
            Call::StyleSheets { sheets } => self.take_style_sheets(sheets),
            Call::ReduceMotion { on } => {
                log::info!("desktop: reduce motion {}", if on { "on" } else { "off" });
                self.scene.set_reduce_motion(on);
            }
            Call::BufferedWindows { on } => {
                log::info!("desktop: buffered windows {}", if on { "on" } else { "off" });
                self.set_buffered_windows(on);
            }
            Call::BufferedOpaque { on } => {
                log::info!(
                    "desktop: opaque parts copied {}",
                    if on { "without blending" } else { "blended" }
                );
                self.set_buffered_opaque(on);
            }
            Call::BufferedDirectResize { on } => {
                log::info!(
                    "desktop: a window being resized is drawn {}",
                    if on { "directly" } else { "buffered" }
                );
                self.set_buffered_direct_resize(on);
            }
            Call::LateInput { on } => {
                log::info!(
                    "desktop: frames start {}",
                    if on { "as late as they can" } else { "as soon as something changes" }
                );
                self.set_late_input(on);
            }
            Call::GpuOverlap { on } => {
                log::info!(
                    "desktop: CPU and GPU work {}",
                    if on { "overlapped" } else { "one after the other" }
                );
                self.set_gpu_overlap(on);
            }
            Call::BackgroundPlane { on } => {
                log::info!(
                    "desktop: the background {}",
                    if on { "on a plane of its own" } else { "drawn with the frame" }
                );
                self.set_background_plane(on);
            }
            Call::Background { value } => self.set_background(Background::parse(value.as_ref())),
            Call::BackgroundGrain { grain } => self.set_background_grain(grain),
            Call::CurveTextOverlay { on } => {
                log::info!("desktop: curve text overlay {}", if on { "on" } else { "off" });
                self.set_curve_overlay(on);
            }
            Call::CurveTextFrom { px } => {
                match px {
                    Some(px) => log::info!("desktop: text from {px} physical px drawn from its curves"),
                    None => log::info!("desktop: curve text from the default size"),
                }
                self.set_curve_threshold(px);
            }
            Call::TextWeight { weight } => {
                log::info!("desktop: text weight {weight}");
                self.set_text_weight(weight);
            }
            Call::FontWeight { weight } => {
                log::info!("desktop: font weight {weight}");
                self.scene.set_font_weight(weight);
            }
            Call::WindowShadows { on } => {
                log::info!("desktop: window shadows {}", if on { "on" } else { "off" });
                self.scene.set_shadows(on);
            }
            Call::SavedWindows { layout } => self.bring_back(layout),
            Call::MinimizeEffect { how } => {
                log::info!("desktop: windows minimize with {how:?}");
                self.minimize_effect = how;
            }
            Call::ReverseScroll { on } => {
                log::info!("desktop: the scroll wheel {}", if on { "reversed" } else { "as it comes" });
                self.reverse_scroll = on;
            }
            Call::ScrollSpeed { speed } => {
                log::info!("desktop: the scroll wheel scrolls {speed}× as far");
                self.scroll_speed = speed;
            }
            Call::Keymaps { chosen, doc, profiles } => self.take_keymaps(chosen, doc, profiles),
            Call::DeviceKeys { keys } => self.take_device_keys(keys),
            Call::AppKeymaps { keymaps } => self.take_app_keymaps(keymaps),
            Call::TimeZone { name } => {
                log::info!(
                    "desktop: the clock shows {}",
                    name.as_deref().unwrap_or("the device's time zone")
                );
                self.time_zone = name.as_deref().and_then(crate::shell::zone_named);
                self.zone_city = name.as_deref().and_then(crate::zones::city_of);
                self.globe_moved();
                if self.scene.node(TOP_BAR).is_some() {
                    let clock = crate::shell::clock_text(self.wall_clock(), self.time_zone.as_ref());
                    crate::shell::set_clock(&mut self.scene, &clock);
                }
            }
            Call::Location { at } => {
                match at {
                    Some((lat, lon)) => log::info!("desktop: the user is at {lat:.2}, {lon:.2}"),
                    None => log::info!("desktop: no place set for the user"),
                }
                self.home_place = at;
                self.globe_moved();
            }
            Call::CapsLockControl { on } => {
                log::info!("desktop: Caps Lock is {}", if on { "another Control key" } else { "Caps Lock" });
                self.caps_lock_control = on;
            }
            Call::TapToClick { on } => {
                log::info!("desktop: tapping a touchpad {}", if on { "clicks" } else { "doesn't click" });
                self.tap_to_click = on;
            }
            Call::KeyRepeat { delay, rate } => {
                log::info!("desktop: keys repeat after {} ms, {rate} times a second", delay.as_millis());
                self.key_repeat = (delay, rate);
            }
            Call::PointerMotion { motion } => {
                log::info!(
                    "desktop: the pointer's speed is {}, its acceleration {}",
                    motion.speed.map_or("each device's own".to_owned(), |s| s.to_string()),
                    motion.acceleration.map_or("each device's own".to_owned(), |a| format!("{a:?}")),
                );
                self.pointer_motion = motion;
            }
            Call::CloseGrace { grace } => {
                log::info!("desktop: apps have {} ms to close a window", grace.as_millis());
                self.close_grace = grace;
            }
            Call::IdleSleep { after } => {
                match after {
                    Some(a) => {
                        log::info!("desktop: on battery, sleeps after {} idle minutes", a.as_secs() / 60)
                    }
                    None => log::info!("desktop: on battery, never sleeps by itself"),
                }
                self.idle.set_after(after, Instant::now());
            }
            Call::SleepAfter { after } => {
                match after {
                    Some(a) => log::info!("desktop: sleeps after {} minutes without input", a.as_secs() / 60),
                    None => log::info!("desktop: never sleeps by itself"),
                }
                self.sleep.set_after(after, Instant::now());
            }
            Call::NightShift { setting } => {
                log::info!("desktop: night shift: {:?}, {} K", setting.schedule, setting.kelvin);
                self.night.set(setting);
                self.scene.mark_dirty();
            }
            Call::Brightness { percent, doc } => {
                self.panel.doc = doc;
                // Without a backlight there's nothing to set; without a setting, it stays.
                if let (Some(now), Some(percent)) = (&mut self.panel.brightness, percent) {
                    *now = percent;
                }
            }
            Call::Gamma { gamma } => {
                log::info!("desktop: gamma {gamma}");
                self.panel.gamma = gamma;
            }
            Call::ColorCorrection { on } => {
                log::info!("desktop: colours {} the monitor", if on { "corrected for" } else { "left as" });
                self.set_color_correction(on);
            }
            Call::CandyCaneTitleBars { on } => {
                log::info!("desktop: candy-cane title bars {}", if on { "on" } else { "off" });
                self.set_candy_cane(on);
            }
            Call::PieMenu { on } => {
                log::info!("desktop: the Apps menu is a {}", if on { "pie" } else { "list" });
                self.pie_menu = on;
            }
            Call::Screen { node, frame } => self.screen_frame(node, frame),
            Call::ScreenEnd { node } => {
                if self.terms.remove(&node).is_some() && self.scene.node(node).is_some() {
                    self.set(node, json!({"_cursor": Value::Null}));
                }
            }
            Call::SurfacePart { node, part, fds } => self.surface_part(node, part, fds),
            Call::SurfaceEnd { node } => {
                if let Some(view) = self.surfaces.remove(&node) {
                    log::info!("surface: {} session {} ended", view.service, view.session);
                    self.clear_surface(node, view.key);
                }
            }
            Call::DrawSurface { id, from, params, fds } => {
                let result = self.draw_surface(from.as_ref(), params, fds).map_err(bad_request);
                self.outbox.push(Out::Respond { id, result: result.map(|()| Value::Null) });
            }
            Call::Cancel { id } if self.withdraw_surface(id) => {}
            Call::Cancel { id } if self.picking.is_some_and(|p| p.id == id) => self.end_pick(None, false),
            Call::Cancel { id } if self.highlight.is_some_and(|h| h.id == id) => self.end_highlight(false),
            Call::Cancel { id } if self.cancel_capture(id) || self.cancel_devices(id) => {}
            Call::Cancel { id } => {
                self.asked_closes.retain(|a| a.id != id);
                self.window_ended(id);
            }
            Call::Doc { node, event } => self.doc_changed(node, event),
            Call::Audio(status) => {
                let playing = self.playing();
                self.audio = status;
                if playing && !self.playing() {
                    self.idle.restart(Instant::now());
                }
                shell::set_media(&mut self.scene, media::shown(self.audio.as_deref()).as_ref());
                self.follow_listener();
            }
            Call::BackupProblem(problem) => {
                self.backup_problem = problem;
                shell::set_backup_notice(&mut self.scene, problem);
                self.show_minimized();
            }
            Call::DiskLow(low) => {
                self.disk_low = low;
                shell::set_disk_notice(&mut self.scene, low);
                self.show_minimized();
            }
            Call::Battery(shown) => {
                self.battery = shown;
                // On a device only: a Mac looks after its own battery.
                if self.restarts {
                    self.low_battery.read_by(Instant::now());
                }
                self.idle.set_on_battery(shown.is_some_and(|b| !b.plugged_in), Instant::now());
                if let Some(lid) = &mut self.lid {
                    // Without a battery, it runs from the wall.
                    lid.set_plugged_in(shown.is_none_or(|b| b.plugged_in), Instant::now());
                }
                shell::set_battery(&mut self.scene, self.seat.bounds().0, shown);
                self.show_minimized();
            }
            Call::Reply { token, result } => self.reply(token, result),
            Call::Blob { hash, app, result } => {
                self.blob_loaded(hash, app, result);
                self.start_exports();
            }
            Call::Tree { service, id, app, result } => self.html_tree_arrived(service, id, app, result),
            Call::Request { id, from, method, params, stream } => {
                self.request_in(id, from, &method, params, stream)
            }
        }
        // Lay out what the call changed, so what depends on layout (a virtual
        // list's visible rows) is sent now, not after some later call or input.
        self.relayout();
        self.drain()
    }

    /// Drop state for nodes that no longer exist.
    pub(super) fn forget_gone(&mut self) {
        let gone: Vec<NodeId> =
            self.terms.keys().copied().filter(|n| self.scene.node(*n).is_none()).collect();
        for node in gone {
            self.terms.remove(&node);
            self.outbox.push(Out::Detach { node });
        }
        let gone: Vec<NodeId> =
            self.surfaces.keys().copied().filter(|n| self.scene.node(*n).is_none()).collect();
        for node in gone {
            if let Some(key) = self.surfaces.remove(&node).and_then(|v| v.key) {
                self.images.remove(&key);
            }
            if self.surface_press == Some(node) {
                self.surface_press = None;
            }
            self.outbox.push(Out::Detach { node });
        }
        let gone: Vec<NodeId> =
            self.follows.keys().copied().filter(|n| self.scene.node(*n).is_none()).collect();
        for node in gone {
            self.follows.remove(&node);
            self.outbox.push(Out::Detach { node });
        }
        if self.wm.forget_gone(&self.scene) {
            self.show_minimized();
        }
        let scene = &self.scene;
        self.revealing.retain(|n, _| scene.node(*n).is_some());
        self.edits.retain(|n, _| scene.node(*n).is_some());
        self.histories.retain(|n, _| scene.node(*n).is_some());
        self.selects_told.retain(|n, _| scene.node(*n).is_some());
        self.pages_told.retain(|n, _| scene.node(*n).is_some());
        self.layout.forget(|n| scene.node(n).is_none());
        if self.focus.is_some_and(|f| scene.node(f).is_none()) {
            self.focus = None;
        }
        self.coasting.retain(|(n, _)| scene.node(*n).is_some());
        if let Some(
            Drag::Slider(n)
            | Drag::Track { node: n, .. }
            | Drag::Scrub(Scrub { node: n, .. })
            | Drag::Text { node: n, .. }
            | Drag::TableEdge { node: n, .. }
            | Drag::Split(n)
            | Drag::Scroll { node: n, .. },
        ) = &self.drag
            && scene.node(*n).is_none()
        {
            self.drag = None;
        }
        if let Some(Drag::Reorder(r)) = self.drag
            && self.scene.node(r.list).is_none()
        {
            self.cancel_reorder();
        }
        if let Some(Drag::Nodes(d)) = &self.drag
            && self.scene.node(d.node).is_none()
        {
            self.cancel_node_drag();
        }
        if let Some(Drag::Canvas(d)) = &self.drag
            && self.scene.node(d.canvas).is_none()
        {
            self.cancel_canvas_drag();
        }
        let scene = &self.scene;
        if let Some(s) = &mut self.settling {
            s.nodes.retain(|n| scene.node(*n).is_some());
        }
    }

    pub(super) fn request_in(
        &mut self,
        id: u64,
        from: Option<Sender>,
        method: &str,
        params: Value,
        stream: bool,
    ) {
        let fail = |message: String| Out::Respond { id, result: Err(bad_request(message)) };
        // The broker stamps every request; a window belongs to whoever opened it.
        let Some(from) = from else { return self.outbox.push(fail("requests need a sender".into())) };
        match method {
            method::OPEN_WINDOW if !stream => {
                self.outbox.push(fail("open_window must be sent as a streamed request".into()))
            }
            method::OPEN_WINDOW => match parse::<OpenWindowParams>(params) {
                Ok(mut p) => {
                    // One that was open before a restart opens as big as it was.
                    let back = self.returning_window(&from, &mut p);
                    // The app's own style sheet, if it sent one. A mistake leaves out
                    // only what it's in, as in a browser; the mistakes go back with
                    // the opened window, so the app's author sees where each is.
                    let parsed = p.style.as_deref().map(crate::style::Sheet::parse);
                    let style_errors: Vec<protocol::scene::StyleError> =
                        parsed.iter().flat_map(|p| &p.errors).map(Into::into).collect();
                    let sheet = parsed.map(|p| std::sync::Arc::new(p.sheet));
                    // The broker's word on which app this is; an app can't claim to be
                    // another. Only a connection with no app identity (a tool, or an
                    // app run by hand on a Mac) is taken at its word, for styling.
                    let app_id = match &from {
                        Sender::App { app, .. } => Some(app.clone()),
                        _ => p.app.clone(),
                    };
                    let screen = self.seat.bounds();
                    let who = format!("{from:?}");
                    let mut reply = self.apps.open(&mut self.scene, from, id, &p, screen);
                    for e in &style_errors {
                        log::warn!(
                            "style: {who}'s sheet for {:?}: left out line {}, column {}: {}",
                            p.title,
                            e.line,
                            e.col,
                            e.message
                        );
                    }
                    if let protocol::WindowEvent::Opened { style_errors: errors, .. } = &mut reply.event {
                        *errors = style_errors;
                    }
                    // One line per window, with where it opened: tools/smoke-checks.ts
                    // counts them and drags one by its title bar.
                    let placed = match &reply.event {
                        protocol::WindowEvent::Opened { window, .. } => self.apps.frame_of(*window),
                        _ => None,
                    }
                    .and_then(|f| Some((f, self.scene.local_rect(f)?)));
                    match placed {
                        Some((f, r)) => log::info!(
                            "apps: opened a window for {who}: {:?} as window {f} at ({}, {}), {}x{}",
                            p.title,
                            r.x,
                            r.y,
                            r.w,
                            r.h
                        ),
                        None => log::info!("apps: opened a window for {who}: {:?}", p.title),
                    }
                    // A new window isn't shown until its app's first frame is in
                    // (or it's waited long enough), then fades and grows in.
                    if let protocol::WindowEvent::Opened { window, .. } = &reply.event
                        && let Some(frame) = self.apps.frame_of(*window)
                    {
                        self.scene.hold(frame);
                        let since = self.last_tick.map_or_else(Instant::now, |t| t.max(Instant::now()));
                        self.revealing.insert(frame, since + REVEAL_WAIT);
                    }
                    if let protocol::WindowEvent::Opened { window, .. } = &reply.event
                        && let Some(content) = self.apps.content_of(*window)
                    {
                        self.window_styles.insert(content, (app_id, sheet));
                        self.restyle_window(content);
                    }
                    let floating = match &reply.event {
                        protocol::WindowEvent::Opened { window, .. } if p.floating => {
                            self.apps.frame_of(*window)
                        }
                        _ => None,
                    };
                    let widget = match &reply.event {
                        protocol::WindowEvent::Opened { window, .. } if p.widget => {
                            self.apps.frame_of(*window)
                        }
                        _ => None,
                    };
                    let opened = match (&back, &reply.event) {
                        (Some(_), protocol::WindowEvent::Opened { window, .. }) => Some(*window),
                        _ => None,
                    };
                    self.restack();
                    self.send(Some(reply));
                    if let (Some(window), Some(back)) = (opened, back) {
                        self.put_back(window, back);
                    }
                    if let Some(frame) = floating {
                        self.floating_opened(frame);
                    }
                    // A widget's app hears where it went, which may not be where it
                    // asked (kept on a smaller screen) or anywhere (a new one).
                    if let Some(frame) = widget {
                        let moved = self.apps.widget_moved(&self.scene, frame);
                        self.send(moved);
                    }
                }
                Err(e) => self.outbox.push(fail(e)),
            },
            method::OFFER_SURFACE if !stream => {
                self.outbox.push(fail("offer_surface must be sent as a streamed request".into()))
            }
            method::OFFER_SURFACE => {
                if let Err(e) = parse(params).and_then(|p| self.offer_surface(id, &from, p)) {
                    self.outbox.push(fail(e));
                }
            }
            method::ACTIVATE | method::WINDOW_ACTIONS | method::RUN_ACTION => {
                let from_assistant =
                    matches!(&from, Sender::App { app, .. } if app == protocol::scene::ASSISTANT_APP);
                if !from_assistant {
                    let message = format!("only the assistant may ask for {method}");
                    let e = BusError { code: protocol::bus::code::PERMISSION_DENIED.into(), message };
                    return self.outbox.push(Out::Respond { id, result: Err(e) });
                }
                let result = match method {
                    method::ACTIVATE => parse::<protocol::scene::ActivateParams>(params).map(|p| {
                        self.activate(&p.app);
                        Value::Null
                    }),
                    method::RUN_ACTION => {
                        parse(params).and_then(|p| self.run_action(&p)).map(|done| json!(done))
                    }
                    _ => Ok(json!(self.actions_behind())),
                };
                self.outbox.push(match result {
                    Ok(v) => Out::Respond { id, result: Ok(v) },
                    Err(e) => fail(e),
                });
            }
            method::DESCRIBE_KEYMAP | method::CAPTURE_CHORD | method::WATCH_DEVICES => {
                // A tool may look, too.
                let may = match &from {
                    Sender::App { app, .. } => app == protocol::scene::SETTINGS_APP,
                    _ => method == method::DESCRIBE_KEYMAP,
                };
                if !may {
                    let message = format!("only Settings may ask for {method}");
                    let e = BusError { code: protocol::bus::code::PERMISSION_DENIED.into(), message };
                    return self.outbox.push(Out::Respond { id, result: Err(e) });
                }
                let result = match method {
                    method::DESCRIBE_KEYMAP => parse(params).map(|p| Some(json!(self.describe_keymap(&p)))),
                    // The keys answer it.
                    method::CAPTURE_CHORD => {
                        parse(params).and_then(|p| self.capture_chord(id, &from, &p)).map(|()| None)
                    }
                    _ if !stream => Err("watch_devices is a streamed request".into()),
                    _ => parse(params).and_then(|p| self.watch_devices(id, &from, &p)).map(|()| None),
                };
                match result {
                    Ok(Some(v)) => self.outbox.push(Out::Respond { id, result: Ok(v) }),
                    Ok(None) => {}
                    Err(e) => self.outbox.push(fail(e)),
                }
            }
            method::RAISE_WINDOW => {
                let raised = parse(params).and_then(|p| self.raise_window(&from, p));
                self.outbox.push(match raised {
                    Ok(raised) => Out::Respond { id, result: Ok(json!({"raised": raised})) },
                    Err(e) => fail(e),
                });
            }
            method::KEEP_WINDOW => {
                let kept = parse(params).and_then(|p| self.keep_window(&from, p));
                self.outbox.push(match kept {
                    Ok(()) => Out::Respond { id, result: Ok(Value::Null) },
                    Err(e) => fail(e),
                });
            }
            method::FULL_SCREEN => {
                let full = parse(params).and_then(|p| self.ask_full_screen(&from, p));
                self.outbox.push(match full {
                    Ok(full_screen) => Out::Respond { id, result: Ok(json!({"full_screen": full_screen})) },
                    Err(e) => fail(e),
                });
            }
            method::RAISE_APP => {
                if !matches!(&from, Sender::Service(s) if s == protocol::session::SERVICE) {
                    let message = format!("only session may ask for {method}");
                    let e = BusError { code: protocol::bus::code::PERMISSION_DENIED.into(), message };
                    return self.outbox.push(Out::Respond { id, result: Err(e) });
                }
                let raised = parse(params).map(|p| self.raise_app(&p));
                self.outbox.push(match raised {
                    Ok(raised) => Out::Respond { id, result: Ok(json!({"raised": raised})) },
                    Err(e) => fail(e),
                });
            }
            method::EXPORT_CANVAS => {
                if let Err(e) = parse(params).and_then(|p| self.export(id, &from, p)) {
                    self.outbox.push(fail(e));
                }
            }
            method::ANSWER_CLOSE => {
                let answered = parse(params).and_then(|p| self.close_answered(&from, p));
                self.outbox.push(match answered {
                    Ok(()) => Out::Respond { id, result: Ok(Value::Null) },
                    Err(e) => fail(e),
                });
            }
            method::COMMIT => {
                let window = params.get("window").and_then(Value::as_u64);
                let held = self.held_slider();
                // Its nodes' places among the others are as it knows them.
                let copying = window.is_some_and(|w| self.lift_stand_ins(w));
                let result =
                    parse::<Commit>(params).and_then(|c| self.apps.commit(&mut self.scene, &from, c));
                match result {
                    Ok((created, style_errors)) => {
                        self.keep_slider(held);
                        // The app's answer to a drop: the nodes go where it put them.
                        if self
                            .settling
                            .as_ref()
                            .is_some_and(|s| Some(s.window) == window && (!s.agree || self.agreed(&s.nodes)))
                        {
                            self.settle();
                        }
                        self.forget_gone();
                        if copying {
                            self.relayout();
                            self.motion();
                        }
                        self.load_bound(&created);
                        for (node, asked) in self.apps.take_asked() {
                            self.do_asked(node, asked);
                        }
                        if let Some(w) = window {
                            self.focus_dialog(w);
                            if let Some(frame) = self.apps.frame_of(w) {
                                self.reveal(frame);
                            }
                        }
                        self.catch_up_focus();
                        self.refresh_menu();
                        self.fill_mark_menu();
                        if self.apps.take_retitled() {
                            self.show_minimized();
                        }
                        let value = if style_errors.is_empty() {
                            Value::Null
                        } else {
                            json!(protocol::scene::CommitResult { style_errors })
                        };
                        self.outbox.push(Out::Respond { id, result: Ok(value) });
                    }
                    Err(e) => self.outbox.push(fail(e)),
                }
            }
            method::GET_CLIPBOARD => {
                if let Sender::App { app, .. } = &from
                    && !self.grants.get(app).is_some_and(|g| g.has(capability::CLIPBOARD))
                {
                    let message = format!("{app} may not read the clipboard");
                    let e = BusError { code: protocol::bus::code::PERMISSION_DENIED.into(), message };
                    return self.outbox.push(Out::Respond { id, result: Err(e) });
                }
                let value = serde_json::to_value(&self.clipboard).expect("serializes");
                self.outbox.push(Out::Respond { id, result: Ok(value) });
            }
            method::CHECK_STYLE => {
                let result = parse::<protocol::scene::CheckStyleParams>(params).map(|p| {
                    let errors: Vec<protocol::scene::StyleError> =
                        crate::style::Sheet::parse(&p.css).errors.iter().map(Into::into).collect();
                    json!(protocol::scene::CheckStyleResult { error: errors.first().cloned(), errors })
                });
                self.outbox.push(Out::Respond {
                    id,
                    result: result.map_err(|e| BusError { code: code::BAD_REQUEST.into(), message: e }),
                });
            }
            method::SET_STYLE => {
                let result = parse::<protocol::scene::SetStyleParams>(params).and_then(|p| {
                    let content = self.apps.content_for(p.window, &from)?;
                    let parsed = p.style.as_deref().map(crate::style::Sheet::parse);
                    let errors: Vec<protocol::scene::StyleError> =
                        parsed.iter().flat_map(|p| &p.errors).map(Into::into).collect();
                    let sheet = parsed.map(|p| std::sync::Arc::new(p.sheet));
                    // Its app stays as the broker named it when it opened, for edits.
                    let app = self.window_styles.get(&content).and_then(|(app, _)| app.clone());
                    self.window_styles.insert(content, (app, sheet));
                    self.restyle_window(content);
                    Ok(json!(protocol::scene::CheckStyleResult { error: errors.first().cloned(), errors }))
                });
                self.outbox.push(Out::Respond {
                    id,
                    result: result.map_err(|e| BusError { code: code::BAD_REQUEST.into(), message: e }),
                });
            }
            method::SYSTEM_STYLE => {
                let style = protocol::scene::SystemStyleResult {
                    css: crate::style::SYSTEM.into(),
                    fonts: self.layout.font_families(),
                    icons: crate::fonts::icon_names(),
                };
                self.outbox.push(Out::Respond { id, result: Ok(json!(style)) });
            }
            method::SCREEN => {
                let (w, h) = self.seat.bounds();
                let info = protocol::scene::ScreenInfo {
                    width: w as u32,
                    height: h as u32,
                    workspaces: WORKSPACES,
                    workspace: self.workspace,
                    scale: self.pixel_scale,
                    frames: self.frame_stats,
                    monitor: self.monitor.as_ref().map(|m| protocol::scene::MonitorInfo {
                        name: m.title(),
                        correctable: self.correction.is_some(),
                    }),
                    brightness: self.panel.brightness,
                    gamma: self.panel.has_gamma,
                    sleeps: self.lid.is_some(),
                };
                self.outbox
                    .push(Out::Respond { id, result: Ok(serde_json::to_value(info).expect("serializes")) });
            }
            method::GPU_MEMORY => {
                let memory = serde_json::to_value(self.gpu_memory).expect("serializes");
                self.outbox.push(Out::Respond { id, result: Ok(memory) });
            }
            method::PROMPT => {
                if from != Sender::Service(protocol::perm::SERVICE.into()) {
                    let message = "only perm may prompt".to_owned();
                    let e = BusError { code: protocol::bus::code::PERMISSION_DENIED.into(), message };
                    return self.outbox.push(Out::Respond { id, result: Err(e) });
                }
                match parse::<PromptParams>(params) {
                    Ok(p) => self.ask(Ask::Perm { id, params: p }),
                    Err(e) => self.outbox.push(fail(e)),
                }
            }
            method::ASK_COMPUTER => {
                if from != Sender::Service(protocol::computers::SERVICE.into()) {
                    let message = "only computers may ask about other computers".to_owned();
                    let e = BusError { code: protocol::bus::code::PERMISSION_DENIED.into(), message };
                    return self.outbox.push(Out::Respond { id, result: Err(e) });
                }
                match parse::<AskComputerParams>(params) {
                    Ok(params) => self.ask(Ask::Computer { id, params }),
                    Err(e) => self.outbox.push(fail(e)),
                }
            }
            method::ASK_PRINT => {
                if from != Sender::Service(protocol::print::SERVICE.into()) {
                    let message = "only print may show the print dialog".to_owned();
                    let e = BusError { code: protocol::bus::code::PERMISSION_DENIED.into(), message };
                    return self.outbox.push(Out::Respond { id, result: Err(e) });
                }
                match parse::<protocol::scene::AskPrintParams>(params) {
                    Ok(p) => self.ask_print(id, p),
                    Err(e) => self.outbox.push(fail(e)),
                }
            }
            method::ASK_PASSPHRASE => {
                // The Passwords app, or Web wanting to fill a password.
                let who = match &from {
                    Sender::App { app, .. } if app == protocol::passwords::APP => {
                        "the Passwords app".to_owned()
                    }
                    Sender::Service(name) if name == protocol::passwords::WEB => "Web".to_owned(),
                    _ => {
                        let message = "only the Passwords app and Web may ask for the passphrase".to_owned();
                        let e = BusError { code: protocol::bus::code::PERMISSION_DENIED.into(), message };
                        return self.outbox.push(Out::Respond { id, result: Err(e) });
                    }
                };
                match parse::<protocol::scene::AskPassphraseParams>(params) {
                    Ok(p) => self.ask_passphrase(id, who, p.setup),
                    Err(e) => self.outbox.push(fail(e)),
                }
            }
            method::INSPECT_WINDOWS
            | method::INSPECT_TREE
            | method::INSPECT_AT
            | method::INSPECT_OVERLAY
            | method::INSPECT_SET
            | method::INSPECT_RESET
            | method::INSPECT_BACKGROUND => {
                let result = self.inspect(&from, method, params);
                self.outbox.push(Out::Respond { id, result });
            }
            method::INSPECT_SOURCE => match self.inspect_source(&from, params) {
                Ok((app, file)) => self.outbox.push(Out::ReadSource { id, app, file }),
                Err(e) => self.outbox.push(Out::Respond { id, result: Err(e) }),
            },
            method::INSPECT_INPUT => {
                // Nothing yet if an app has still to say whether it closes a window.
                if let Some(result) = self.inspect_input(id, &from, params).transpose() {
                    self.outbox.push(Out::Respond { id, result });
                }
            }
            method::INSPECT_PICK => match self.may_inspect(&from) {
                Err(e) => self.outbox.push(Out::Respond { id, result: Err(e) }),
                Ok(()) if !stream => self.outbox.push(fail("inspect_pick is a streamed request".into())),
                Ok(()) => self.start_pick(id),
            },
            method::INSPECT_HIGHLIGHT => match self.may_inspect(&from) {
                Err(e) => self.outbox.push(Out::Respond { id, result: Err(e) }),
                Ok(()) if !stream => self.outbox.push(fail("inspect_highlight is a streamed request".into())),
                Ok(()) => match parse::<protocol::scene::InspectPicked>(params) {
                    Ok(node) => self.start_highlight(id, node),
                    Err(e) => self.outbox.push(fail(e)),
                },
            },
            method::SHARE_START | method::SHARE_STOP | method::SHARE_WATCH => {
                if let Err(e) = self.may_share(&from) {
                    return self.outbox.push(Out::Respond { id, result: Err(e) });
                }
                match method {
                    method::SHARE_START => self.sharing.start(id, &mut self.outbox),
                    method::SHARE_STOP => self.stop_sharing(Some(id)),
                    _ if !stream => self.outbox.push(fail("share_watch is a streamed request".into())),
                    _ => self.sharing.watch(id, &mut self.outbox),
                }
            }
            method::CONTROL_START if !stream => {
                self.outbox.push(fail("control_start is a streamed request".into()))
            }
            method::CONTROL_START => self.start_control(id, &from),
            method::CONTROL_INPUT => {
                let result = self.control_input(&from, params);
                self.outbox.push(Out::Respond { id, result });
            }
            method::SLEEP | method::WAKE => {
                // Apps may not: one could keep the screen dark.
                if let Sender::App { app, .. } = &from {
                    let message = format!("{app} may not put the display to sleep or wake it");
                    let e = BusError { code: code::PERMISSION_DENIED.into(), message };
                    return self.outbox.push(Out::Respond { id, result: Err(e) });
                }
                if method == method::SLEEP {
                    self.sleep();
                } else {
                    self.wake();
                }
                self.outbox.push(Out::Respond { id, result: Ok(Value::Null) });
            }
            method::SET_CLIPBOARD => match parse::<Clipboard>(params).and_then(|c| c.check().map(|()| c)) {
                Ok(c) => {
                    let app = match &from {
                        Sender::App { app, .. } => Some(app.as_str()),
                        _ => None,
                    };
                    self.copy(c, app);
                    self.outbox.push(Out::Respond { id, result: Ok(Value::Null) });
                }
                Err(e) => self.outbox.push(fail(e)),
            },
            other => self.outbox.push(fail(format!("the compositor has no method {other:?}"))),
        }
    }

    /// Answer one of the inspector's methods. Apps may not: a window's props hold
    /// what's in it, and an app could read every other app's windows.
    pub(super) fn inspect(&mut self, from: &Sender, method: &str, params: Value) -> Result<Value, BusError> {
        use crate::inspect;
        use protocol::scene::*;
        self.may_inspect(from)?;
        let not_found = |message: String| BusError { code: "not_found".into(), message };
        // Lay out anything changed since the last frame, so where nodes are drawn
        // and what their text needs agree.
        self.layout.run(&mut self.scene);
        let active = self.top_window();
        let value = match method {
            method::INSPECT_BACKGROUND => json!(self.background_report(Instant::now())),
            method::INSPECT_WINDOWS => {
                let mut windows = inspect::windows(&self.scene, &self.apps, active);
                for w in &mut windows {
                    w.memory = self.window_memory(w.window);
                }
                json!(InspectWindowsResult { windows })
            }
            method::INSPECT_TREE => {
                let p = parse::<InspectTreeParams>(params).map_err(bad_request)?;
                let window = self.pick_window(p.window, p.app.as_deref(), active)?;
                let info = self
                    .window_info(window, active)
                    .ok_or_else(|| not_found(format!("window {window} isn't on screen")))?;
                let (root, omitted) = inspect::tree(&self.scene, &self.apps, &mut self.layout, window)
                    .ok_or_else(|| not_found(format!("window {window} has no content")))?;
                let follows_height = (self.apps.content_of(window))
                    .and_then(|content| self.layout.follows_height(&self.scene, content, 100.0));
                json!(InspectTreeResult { window: info, root, omitted, follows_height })
            }
            method::INSPECT_AT => {
                let p = parse::<InspectAtParams>(params).map_err(bad_request)?;
                let path = inspect::node_at(&self.scene, p.x, p.y)
                    .map(|n| inspect::path_to(&self.scene, n))
                    .unwrap_or_default();
                let window = path
                    .first()
                    .and_then(|&top| self.apps.window_of(top))
                    .and_then(|w| self.window_info(w, active));
                let path = inspect::describe_all(&self.scene, &self.apps, &mut self.layout, &path);
                json!(InspectAtResult { window, path })
            }
            method::INSPECT_SET => {
                let p = parse::<InspectSetParams>(params).map_err(bad_request)?;
                let window = self.pick_window(p.window, p.app.as_deref(), active)?;
                let id = (self.apps.scene_node(window, p.node))
                    .ok_or_else(|| not_found(format!("window {window} has no node {}", p.node)))?;
                let kind = self.scene.node(id).map_or(NodeKind::Group, |n| n.kind);
                inspect::check_edit(kind, &p.props).map_err(bad_request)?;
                self.scene.override_props(id, p.props);
                self.layout.run(&mut self.scene);
                let node = inspect::describe_all(&self.scene, &self.apps, &mut self.layout, &[id]).pop();
                json!(node)
            }
            method::INSPECT_RESET => {
                let p = parse::<InspectResetParams>(params).map_err(bad_request)?;
                let window = self.pick_window(p.window, p.app.as_deref(), active)?;
                let nodes = match p.node {
                    Some(own) => vec![
                        (self.apps.scene_node(window, own))
                            .ok_or_else(|| not_found(format!("window {window} has no node {own}")))?,
                    ],
                    None => {
                        let content = self.apps.content_of(window);
                        let in_window = |id: NodeId| {
                            Some(id) == content || self.apps.app_node(id).is_some_and(|(w, _)| w == window)
                        };
                        self.scene.overridden_nodes().into_iter().filter(|&id| in_window(id)).collect()
                    }
                };
                let reset =
                    nodes.into_iter().map(|id| self.scene.reset_overrides(id, &p.props)).sum::<usize>();
                json!(InspectResetResult { reset: reset as u64 })
            }
            _ => {
                let p = parse::<InspectOverlayParams>(params).map_err(bad_request)?;
                self.set_inspector(p);
                json!(self.inspector.state)
            }
        };
        Ok(value)
    }

    /// Whose source `inspect_source` asks for, and which file, once `from` is
    /// known to be allowed it: the app comes from the window, so only an app with
    /// a window open can be named. Reading it waits on `db`, so that's done off
    /// the frame loop ([`Out::ReadSource`]).
    fn inspect_source(&mut self, from: &Sender, params: Value) -> Result<(String, Option<String>), BusError> {
        use protocol::scene::{InspectSourceParams, NO_SOURCE};
        self.may_inspect(from)?;
        let p = parse::<InspectSourceParams>(params).map_err(bad_request)?;
        let window = self.pick_window(p.window, p.app.as_deref(), self.top_window())?;
        let none = |message: &str| BusError { code: NO_SOURCE.into(), message: message.into() };
        match self.apps.window_owner(window) {
            None => Err(none("This window is a system service's; it has no app source.")),
            Some(app) if app.starts_with("conn:") => {
                Err(none("This app was run by hand, not installed, so there's no installed source to show."))
            }
            Some(app) => Ok((app, p.file)),
        }
    }

    /// Whether `from` may use the inspector's methods: tools and services may, and
    /// apps granted `inspect` (the Inspector). Other apps may not: a window's
    /// props hold what's in it, and an app could read every other app's windows.
    /// `inspect_input`: the events, handled as if a person had made them, while
    /// the three gates hold: this compositor allows it, the sender is no app, and
    /// no prompt waits for the person (checked before every event, as one may
    /// open part way through).
    pub(super) fn inspect_input(
        &mut self,
        id: u64,
        from: &Sender,
        params: Value,
    ) -> Result<Option<Value>, BusError> {
        use crate::injected::Step;
        use protocol::scene::{InspectInputParams, MAX_INPUT_EVENTS};
        let refuse = |code: &str, message: String| BusError { code: code.into(), message };
        if !self.injected_input {
            return Err(refuse(
                code::PERMISSION_DENIED,
                "this compositor doesn't take injected input (start it with --inject)".into(),
            ));
        }
        if let Sender::App { app, .. } = from {
            return Err(refuse(code::PERMISSION_DENIED, format!("{app} may not inject input")));
        }
        let p: InspectInputParams = serde_json::from_value(params)
            .map_err(|e| refuse(code::BAD_REQUEST, format!("bad params: {e}")))?;
        if p.events.len() > MAX_INPUT_EVENTS {
            return Err(refuse(code::BAD_REQUEST, format!("at most {MAX_INPUT_EVENTS} events a request")));
        }
        let steps = crate::injected::steps(&p.events).map_err(|e| refuse(code::BAD_REQUEST, e))?;
        // What the inputs send is held here and put back after, so it goes out
        // ahead of this answer, as the backends' own input would.
        let mut sent = std::mem::take(&mut self.outbox);
        let mut asked = closing::AskedCloses::new(id, p.events.len() as u32);
        for (n, step) in steps.into_iter().enumerate() {
            if !self.prompts.is_empty() {
                self.outbox.splice(0..0, sent);
                let message =
                    format!("a prompt is waiting for the person; {n} inputs were handled before it");
                return Err(refuse(code::PERMISSION_DENIED, message));
            }
            sent.extend(match step {
                Step::Input(input) => self.input(input).1,
                Step::Action { action, window } => {
                    let (done, closing, outs) = self.do_action(&action, window);
                    asked.add(done, closing);
                    outs
                }
                Step::PadButton { device, button } => {
                    for (done, closing) in self.pad_button(&device, button, &mut Effect::default()) {
                        asked.add(done, closing);
                    }
                    self.drain()
                }
            });
        }
        self.outbox.splice(0..0, sent);
        if asked.waiting() {
            self.asked_closes.push(asked);
            return Ok(None);
        }
        Ok(Some(asked.answer()))
    }
}
