//! Permission checks, sleeping and waking, screen sharing, and picking a window.

use super::*;

/// How long the machine sleeps before it wakes to look at the battery, in seconds.
const LOOK_EVERY: u64 = 3600;

/// A video that has shown no frame for this long isn't playing.
const VIDEO_STOPPED: Duration = Duration::from_secs(5);

impl Desktop {
    pub(super) fn may_inspect(&self, from: &Sender) -> Result<(), BusError> {
        match from {
            Sender::App { app, .. } if !self.grants.get(app).is_some_and(|g| g.has(capability::INSPECT)) => {
                let message = format!("{app} may not inspect windows");
                Err(BusError { code: code::PERMISSION_DENIED.into(), message })
            }
            _ => Ok(()),
        }
    }

    /// Whether `from` may turn screen sharing on and off and see who watches: tools
    /// and services may, and apps granted `share` (Settings).
    pub(super) fn may_share(&self, from: &Sender) -> Result<(), BusError> {
        match from {
            Sender::App { app, .. } if !self.grants.get(app).is_some_and(|g| g.has(capability::SHARE)) => {
                let message = format!("{app} may not share the screen");
                Err(BusError { code: code::PERMISSION_DENIED.into(), message })
            }
            _ => Ok(()),
        }
    }

    /// Turn sharing off: `share_stop` request `id`, or the top bar with none. A
    /// viewer still being asked about goes with it.
    pub(super) fn stop_sharing(&mut self, id: Option<u64>) {
        self.sharing.stop(id, &mut self.outbox);
        self.withdraw_prompt(|a| matches!(a, Ask::Viewer { .. }));
    }

    /// The top bar's word on who else sees the screen or controls it, and whether it's
    /// being recorded.
    pub(super) fn show_sharing(&mut self) {
        let label = match (self.sharing.indicator(), self.controlled()) {
            (shared, false) => shared,
            (None, true) => Some("● Controlled"),
            (Some(_), true) => Some("● Shared, controlled"),
        };
        let label = match label {
            _ if !self.recording() => label,
            None => Some("● Recording"),
            Some(_) => Some("● Recording, shared"),
        };
        shell::set_sharing(&mut self.scene, label);
    }

    // --- Sleep ---------------------------------------------------------------------

    /// Whether the display sleeps: the backends draw nothing and turn it off.
    pub fn asleep(&self) -> bool {
        self.sleep.is_asleep()
    }

    /// Put the display to sleep, from the Apps menu or the bus. The next key,
    /// press or pointer motion (after [`sleep::GRACE`]) wakes it.
    pub fn sleep(&mut self) {
        self.close_menu();
        // There's nothing more to see.
        self.stop_recording();
        if self.sleep.sleep(Instant::now()) {
            log::info!("desktop: asleep");
            // Asleep, the device may be left alone: lock the password vault.
            self.request(None, protocol::passwords::SERVICE, protocol::passwords::method::LOCK, Value::Null);
            // So the hosted backend draws its black frame.
            self.scene.mark_dirty();
        }
    }

    /// When the display goes to sleep by itself if nothing is touched before: never
    /// while it's shared, so a viewer watching isn't left with a dark screen, or recorded.
    pub(super) fn idle_sleep_at(&self) -> Option<Instant> {
        if self.sharing.wanted() || self.recording() {
            return None;
        }
        self.sleep.idle_until()
    }

    /// Wake the display without input (the bus's `wake`).
    pub fn wake(&mut self) {
        if self.sleep.wake(Instant::now()) {
            log::info!("desktop: awake");
            self.scene.mark_dirty();
        }
    }

    // --- The whole machine's sleep (see crate::lid) ----------------------------------

    /// Sleep, from the Apps menu: the machine's, where it can, or else the display's.
    pub(super) fn sleep_machine(&mut self) {
        self.sleep();
        if let Some(lid) = &mut self.lid {
            lid.ask_soon(Instant::now());
        }
    }

    /// The lid was closed or opened.
    pub fn lid_moved(&mut self, closed: bool) -> Vec<Out> {
        if let Some(lid) = &mut self.lid
            && lid.moved(closed, Instant::now())
        {
            log::info!("desktop: the lid is {}", if closed { "closed" } else { "open" });
            if !closed {
                self.wake();
            }
        }
        self.drain()
    }

    /// Ask session for sleep if it's time to: first the display goes dark, and the
    /// machine follows a moment later. `closed` reads the lid, whose word counts for
    /// more than the last event's.
    pub(super) fn tick_lid(&mut self, now: Instant, closed: impl Fn(&std::path::Path) -> Option<bool>) {
        // Nearly empty, it's shut down rather than put to sleep.
        if self.low_battery.deciding() {
            return;
        }
        let Some(lid) = &mut self.lid else { return };
        if !lid.is_due(now) {
            return;
        }
        let dark = self.sleep.is_asleep();
        let shut = closed("/".as_ref()).unwrap_or(lid.is_closed());
        if !lid.from_menu() && !shut {
            return self.resumed(Some(false));
        }
        if !dark && lid.is_resuming() {
            return self.resumed(Some(shut));
        }
        if !dark {
            lid.ask_soon(now);
            return self.sleep();
        }
        // Alarms go off even while it sleeps, the next as schedd says now: one that
        // repeats sets its next time as it rings. Without an answer, it sleeps anyway.
        if !std::mem::replace(&mut self.alarm_asked, true) {
            lid.wait(now);
            let (to, method, params) = crate::idle::Question::Alarms.request();
            return self.request(Some(Pending::NextAlarm), to, method, params);
        }
        let wall = self.wall_ms();
        if self.stay_for_alarm(shut, now, wall) {
            return;
        }
        let Some(lid) = &mut self.lid else { return };
        if lid.ask() {
            self.alarm_asked = false;
            // It wakes now and then to see that the battery isn't running out.
            let look = self.battery.is_some().then_some(LOOK_EVERY);
            let alarm = self.idle.sleep_at_most(wall);
            let wake_after = look.into_iter().chain(alarm).min();
            let params = json!(protocol::session::SuspendParams { lid_closed: shut, wake_after });
            self.request(
                Some(Pending::Suspend),
                protocol::session::SERVICE,
                protocol::session::method::SUSPEND,
                params,
            );
        }
    }

    /// If an alarm is about to go off, stay awake for it, the screen still dark, and
    /// sleep on once it has rung for long enough. Returns whether one is.
    fn stay_for_alarm(&mut self, shut: bool, now: Instant, wall: i64) -> bool {
        let Some(lid) = &mut self.lid else { return false };
        let Some(left) = self.idle.alarm_near(now, wall) else { return false };
        log::info!("desktop: awake for an alarm in {} s", left.as_secs());
        self.alarm_asked = false;
        lid.sleep_on_at(shut, now + left + crate::idle::ring_for(shut));
        true
    }

    /// When the lid or the Apps menu next has the machine sleep.
    pub(super) fn sleep_due(&self) -> Option<Instant> {
        self.lid.as_ref().filter(|_| !self.low_battery.deciding()).and_then(|l| l.due())
    }

    /// session answered `suspend` at `now`, with the lid `closed`.
    pub(super) fn suspended(&mut self, result: Result<Value, BusError>, closed: Option<bool>, now: Instant) {
        let slept = match result {
            Ok(v) => serde_json::from_value::<protocol::session::Suspended>(v).ok(),
            Err(e) => {
                log::warn!("desktop: didn't sleep: {}", e.message);
                None
            }
        };
        if let Some(slept) = &slept {
            self.low_battery.slept(slept.secs);
            if self.battery.is_some() {
                self.low_battery.read_by(now + Duration::from_secs(1));
            }
        }
        if slept.is_some_and(|s| s.timed) && self.asleep() {
            let wall = self.wall_ms();
            let closed = closed.unwrap_or(self.lid.as_ref().is_some_and(|l| l.is_closed()));
            if !self.stay_for_alarm(closed, now, wall)
                && let Some(lid) = &mut self.lid
            {
                lid.sleep_on(closed, now);
            }
            return;
        }
        self.resumed(closed);
    }

    // --- Left alone on battery (see crate::idle) -------------------------------------

    /// Whether audiod is playing.
    pub(super) fn playing(&self) -> bool {
        self.audio.as_ref().is_some_and(|a| a.state == protocol::audio::PlayState::Playing)
    }

    pub(super) fn wall_ms(&self) -> i64 {
        let now = self.wall_clock().duration_since(SystemTime::UNIX_EPOCH);
        now.map_or(0, |d| d.as_millis() as i64)
    }

    /// When the machine sleeps by itself, or at least looks whether it can.
    pub(super) fn idle_due(&self) -> Option<Instant> {
        let free = self.lid.as_ref().is_some_and(|l| !l.is_busy()) && !self.low_battery.deciding();
        if free { self.idle.due(self.sleep.touched()) } else { None }
    }

    /// Look, if it's time to, whether anything is going on that the desktop knows of; if
    /// not, ask the services. `remote_login` says whether someone's logged in.
    pub(super) fn tick_idle(&mut self, now: Instant, remote_login: impl Fn() -> bool) {
        use crate::idle::{Hold, Question};
        if self.idle_due().is_none_or(|t| now < t) {
            return;
        }
        let hold = if self.playing() {
            Some(Hold::Music)
        } else if self.video_at.is_some_and(|t| now.saturating_duration_since(t) < VIDEO_STOPPED) {
            Some(Hold::Video)
        } else if self.sharing.wanted() || self.recording() || self.controlled() {
            Some(Hold::Shared)
        } else {
            remote_login().then_some(Hold::RemoteLogin)
        };
        if let Some(hold) = hold {
            log::debug!("desktop: idle, but awake for: {hold:?}");
            return self.idle.put_off(now);
        }
        self.idle.ask();
        for question in Question::ALL {
            let (to, method, params) = question.request();
            self.request(Some(Pending::Idle(question)), to, method, params);
        }
    }

    /// A service said at `now` whether it's busy, or when the next alarm is.
    pub(super) fn idle_answered(
        &mut self,
        question: crate::idle::Question,
        answer: Option<Value>,
        now: Instant,
    ) {
        use crate::idle::Verdict;
        let (touched, wall) = (self.sleep.touched(), self.wall_ms());
        match self.idle.answered(question, answer, touched, now, wall) {
            Some(Verdict::Sleep) if self.lid.as_ref().is_some_and(|l| !l.is_busy()) => {
                log::info!("desktop: idle on battery, going to sleep");
                self.sleep_machine();
            }
            Some(Verdict::Held(hold)) => log::debug!("desktop: idle, but awake for: {hold:?}"),
            Some(Verdict::Alarm) => log::info!("desktop: idle, but awake for an alarm"),
            Some(Verdict::Sleep | Verdict::Never) | None => {}
        }
    }

    // --- The battery running out (see crate::low_battery) ---------------------------

    pub(super) fn tick_battery(&mut self, now: Instant) {
        if self.low_battery.due().is_some_and(|t| now >= t) {
            self.low_battery.reading();
            let (to, method) = (protocol::sysmon::SERVICE, protocol::sysmon::method::BATTERY);
            self.request(Some(Pending::Battery), to, method, Value::Null);
        }
    }

    /// The battery was read at `now`.
    pub(super) fn battery_read(&mut self, battery: Option<&protocol::sysmon::Battery>, now: Instant) {
        use crate::low_battery::Act;
        match self.low_battery.read(battery, now) {
            Act::Nothing => {}
            Act::Warn(percent) => {
                log::info!("desktop: the battery is low, at {percent}%");
                self.withdraw_prompt(|a| matches!(a, Ask::LowBattery { .. }));
                self.ask(Ask::LowBattery { percent });
            }
            Act::Countdown => {
                log::warn!("desktop: the battery is nearly empty; shutting down in a minute");
                self.withdraw_prompt(|a| matches!(a, Ask::LowBattery { .. } | Ask::EmptyBattery));
                self.ask_first(Ask::EmptyBattery);
            }
            Act::CallOff => {
                log::info!("desktop: not shutting down after all");
                self.withdraw_prompt(|a| matches!(a, Ask::EmptyBattery));
            }
            Act::ShutDown => {
                log::warn!("desktop: shutting down, as the battery is nearly empty");
                self.request(
                    None,
                    protocol::session::SERVICE,
                    protocol::session::method::SHUTDOWN,
                    Value::Null,
                );
            }
        }
    }

    /// The machine is awake again, or never slept, with the lid `closed`, if that's
    /// known. The display stays dark while nobody can see it.
    pub(super) fn resumed(&mut self, closed: Option<bool>) {
        self.alarm_asked = false;
        self.idle.forget_alarm();
        let Some(lid) = &mut self.lid else { return };
        lid.woke(closed.unwrap_or(lid.is_closed()), Instant::now());
        if !lid.wants_sleep() {
            self.wake();
        }
    }

    // --- Screen sharing, for the backend ------------------------------------------

    /// The backend can share the screen, with viewers on `port`.
    pub fn share_available(&mut self, port: u16) {
        self.sharing.set_available(port);
    }

    /// Whether the user wants sharing on; the backend starts or stops it to match.
    pub fn share_wanted(&self) -> bool {
        self.sharing.wanted()
    }

    /// The port viewers connect to.
    pub fn share_port(&self) -> u16 {
        self.sharing.port()
    }

    /// The backend tried to start sharing.
    pub fn share_started(&mut self, result: Result<(), String>) {
        self.sharing.started(result, &mut self.outbox);
    }

    /// Sharing stopped on its own, for `error`.
    pub fn share_stopped(&mut self, error: String) {
        self.sharing.stopped(error, &mut self.outbox);
        self.withdraw_prompt(|a| matches!(a, Ask::Viewer { .. }));
    }

    /// Viewer `id` connected from `address`. Returns whether it waits for the user
    /// (who is asked now); if not, the backend drops it.
    pub fn share_viewer_joined(&mut self, id: u64, address: &str) -> bool {
        if !self.sharing.viewer_joined(id, address, Instant::now(), &mut self.outbox) {
            return false;
        }
        // A newer viewer replaces one still waiting to be asked about.
        self.withdraw_prompt(|a| matches!(a, Ask::Viewer { .. }));
        self.ask(Ask::Viewer { id, address: address.to_owned() });
        true
    }

    /// Viewer `id` disconnected (or was dropped).
    pub fn share_viewer_left(&mut self, id: u64) {
        self.sharing.viewer_left(id, &mut self.outbox);
        self.withdraw_prompt(|a| matches!(a, Ask::Viewer { id: v, .. } if *v == id));
    }

    /// The user's answers about viewers since the last call: viewer id, and whether
    /// it may watch.
    pub fn take_share_verdicts(&mut self) -> Vec<(u64, bool)> {
        self.sharing.take_verdicts()
    }

    /// Start `inspect_pick` request `id`: box what's under the pointer until the
    /// user clicks a node. An earlier pick still open ends, unanswered.
    pub(super) fn start_pick(&mut self, id: u64) {
        let hover_was = match self.picking.take() {
            Some(old) => {
                self.outbox.push(Out::Respond { id: old.id, result: Ok(Value::Null) });
                old.hover_was
            }
            None => self.inspector.state.hover,
        };
        self.picking = Some(Picking { id, hover_was });
        self.set_inspector(protocol::scene::InspectOverlayParams { hover: Some(true), ..Default::default() });
    }

    /// End the pick, sending what was picked, if anything, and putting the hover
    /// box back as it was. `answer` is false when the request was cancelled.
    pub(super) fn end_pick(&mut self, picked: Option<protocol::scene::InspectPicked>, answer: bool) {
        let Some(p) = self.picking.take() else { return };
        if let Some(picked) = picked {
            self.outbox.push(Out::Part { id: p.id, data: json!(picked) });
        }
        if answer {
            self.outbox.push(Out::Respond { id: p.id, result: Ok(Value::Null) });
        }
        self.set_inspector(protocol::scene::InspectOverlayParams {
            hover: Some(p.hover_was),
            ..Default::default()
        });
    }

    /// Start `inspect_highlight` request `id`: box `node` on screen while it's
    /// open. One that was open ends, its place taken.
    pub(super) fn start_highlight(&mut self, id: u64, node: protocol::scene::InspectPicked) {
        if self.apps.scene_node(node.window, node.node).is_none() {
            let message = format!("window {} has no node {}", node.window, node.node);
            let e = BusError { code: "not_found".into(), message };
            return self.outbox.push(Out::Respond { id, result: Err(e) });
        }
        self.end_highlight(true);
        self.highlight = Some(super::Highlight { id, node });
        self.inspect_chosen();
    }

    /// End the open `inspect_highlight`, if there is one, answering it unless it
    /// was cancelled, and take its box off the screen.
    pub(super) fn end_highlight(&mut self, answer: bool) {
        let Some(h) = self.highlight.take() else { return };
        if answer {
            self.outbox.push(Out::Respond { id: h.id, result: Ok(Value::Null) });
        }
        self.inspect_chosen();
    }

    /// Point the chosen box at the highlighted node, as its scene id now (an app
    /// may make it again); a highlight whose window closed ends.
    pub(super) fn inspect_chosen(&mut self) {
        if let Some(h) = self.highlight
            && self.apps.frame_of(h.node.window).is_none()
        {
            self.highlight = None;
            self.outbox.push(Out::Respond { id: h.id, result: Ok(Value::Null) });
        }
        let chosen = self.highlight.and_then(|h| self.apps.scene_node(h.node.window, h.node.node));
        if chosen != self.inspector.chosen {
            self.inspector.chosen = chosen;
            self.scene.mark_dirty();
        }
    }

    /// The app node at (`x`, `y`) for a pick: the innermost node there that's an
    /// app's own (or a window's content area), as its window and the app's id.
    pub(super) fn pick_at(&self, x: f32, y: f32) -> Option<protocol::scene::InspectPicked> {
        let node = crate::inspect::node_at(&self.scene, x, y)?;
        crate::inspect::path_to(&self.scene, node).into_iter().rev().find_map(|id| {
            if let Some((window, node)) = self.apps.app_node(id) {
                return Some(protocol::scene::InspectPicked { window, node });
            }
            let window = crate::inspect::window_of(&self.scene, &self.apps, id)?;
            (self.apps.content_of(window) == Some(id))
                .then_some(protocol::scene::InspectPicked { window, node: protocol::scene::CONTENT })
        })
    }

    /// The window an inspector method names: window `window`, or app `app`'s
    /// newest, or with neither, the frontmost (`active` is its frame).
    pub(super) fn pick_window(
        &self,
        window: Option<u64>,
        app: Option<&str>,
        active: Option<NodeId>,
    ) -> Result<u64, BusError> {
        match (window, app) {
            (Some(w), _) => self.apps.frame_of(w).map(|_| w),
            (None, Some(app)) => {
                self.apps.windows().filter(|&w| self.apps.window_owner(w).as_deref() == Some(app)).max()
            }
            (None, None) => active.and_then(|f| self.apps.window_of(f)),
        }
        .ok_or_else(|| BusError { code: "not_found".into(), message: "no such window".into() })
    }

    /// If the app just replaced the focused text widget's text, move the caret
    /// to fit it.
    pub(super) fn catch_up_focus(&mut self) {
        let Some(node) = self.focus else { return };
        if !matches!(self.kind(node), Some(NodeKind::TextField | NodeKind::TextArea)) {
            return;
        }
        let shown = self.text_value(node);
        if self.edits.get(&node).is_some_and(|e| e.text() != shown) {
            self.edit(node, |_| None);
        }
    }
}
