//! Closing windows and quitting apps: the app is asked first, and has
//! [`Desktop::close_grace`] to say what it's doing about it. One that says nothing
//! (it's hung, say) has its window closed, and is ended if that was its last.

use super::actions::{Acted, By};
use super::*;
use protocol::scene::{
    ActionDone, AnswerCloseParams, CloseAnswer, CloseOutcome, InspectInputResult, RaiseAppParams,
    RaiseWindowParams,
};

/// How soon after the user's last key or press an app may raise a window of
/// its own that isn't on top.
const RAISE_GRACE: Duration = Duration::from_secs(3);

/// A window whose app was asked to close it and hasn't answered.
pub(super) struct Closing {
    until: Instant,
    /// The whole app was asked to quit.
    quit: bool,
}

/// A script's `inspect_input`, with what became of its actions so far: it's
/// answered once every window they asked to close has settled.
pub(super) struct AskedCloses {
    pub id: u64,
    result: InspectInputResult,
    /// The windows still to settle, each with the action that asked.
    windows: Vec<(u64, usize)>,
}

impl AskedCloses {
    pub fn new(id: u64, applied: u32) -> AskedCloses {
        AskedCloses { id, result: InspectInputResult { applied, actions: Vec::new() }, windows: Vec::new() }
    }

    /// Add an action that was done, and the windows it asked to close.
    pub fn add(&mut self, done: ActionDone, closing: Vec<u64>) {
        let n = self.result.actions.len();
        self.windows.extend(closing.into_iter().map(|w| (w, n)));
        self.result.actions.push(done);
    }

    pub fn waiting(&self) -> bool {
        !self.windows.is_empty()
    }

    pub fn answer(self) -> Value {
        json!(self.result)
    }

    fn settle(&mut self, window: u64, how: CloseOutcome) {
        let actions = &mut self.result.actions;
        self.windows.retain(|&(w, n)| {
            if w == window {
                actions[n].close = actions[n].close.max(Some(how));
            }
            w != window
        });
    }
}

impl Desktop {
    /// Close the top window, or (`quit`) quit its app: every window it has is asked
    /// to close, and an app ends once it has none. A floating window is put away.
    pub(super) fn close_top(&mut self, quit: bool) -> Acted {
        let mut acted = Acted::default();
        let Some(frame) = self.top_window() else { return acted };
        if self.apps.is_floating(frame) {
            self.hide_floating(frame);
        } else if let Some(window) = self.apps.window_of(frame) {
            acted.closing = if quit { self.apps.windows_with(window) } else { vec![window] };
            for &w in &acted.closing {
                self.ask_to_close(w, quit);
            }
        } else {
            return acted;
        }
        acted.by = Some(By::System);
        acted
    }

    /// Ask window `window`'s app to close it. Asked again before it has answered,
    /// it has no longer than it had.
    pub(super) fn ask_to_close(&mut self, window: u64, quit: bool) {
        if let Some(c) = self.closing.get_mut(&window) {
            if c.quit || !quit {
                return;
            }
            c.quit = true;
        } else {
            self.closing.insert(window, Closing { until: Instant::now() + self.close_grace, quit });
        }
        let reply = self.apps.close_event(window, quit);
        self.send(reply);
    }

    /// An app's answer: it's seeing to it (or won't), so its time no longer runs out.
    /// What it asks the user about, the user has to see.
    pub(super) fn close_answered(&mut self, from: &Sender, p: AnswerCloseParams) -> Result<(), String> {
        if !self.apps.owned_by(p.window, from) {
            return Err(format!("no window {} of yours", p.window));
        }
        self.close_settled(
            p.window,
            match p.answer {
                CloseAnswer::Holding => CloseOutcome::Holding,
                CloseAnswer::Refuse => CloseOutcome::Refuse,
            },
        );
        if self.closing.remove(&p.window).is_some()
            && p.answer == CloseAnswer::Holding
            && let Some(frame) = self.apps.frame_of(p.window)
            && self.top_window() != Some(frame)
        {
            self.bring_forward(frame);
        }
        Ok(())
    }

    /// `raise_window`: bring one of the asking app's own windows forward (one
    /// showing a document opened again, say). So an app behind can't take the
    /// keyboard, only while one of its windows is on top, or just after the user
    /// pressed a key or clicked (opening a document in Files). Whether it was.
    pub(super) fn raise_window(&mut self, from: &Sender, p: RaiseWindowParams) -> Result<bool, String> {
        if !self.apps.owned_by(p.window, from) {
            return Err(format!("no window {} of yours", p.window));
        }
        let Some(frame) = self.apps.frame_of(p.window) else { return Ok(false) };
        let ours = self.top_app().is_some_and(|top| matches!(from, Sender::App { app, .. } if *app == top));
        let just_asked = self.last_asked.is_some_and(|at| at.elapsed() < RAISE_GRACE);
        if !(ours || just_asked) {
            return Ok(false);
        }
        self.bring_forward(frame);
        Ok(true)
    }

    /// `raise_app`, from session: bring app `p.app`'s topmost window forward for
    /// app `p.asker`, only while the asker's window is on top (unlike
    /// `raise_window`, a recent key or click isn't enough, as it may have been
    /// meant for another app). An app with no window is left alone, not launched
    /// as `activate` would: it's running, so that would restart it. Whether one was
    /// raised.
    pub(super) fn raise_app(&mut self, p: &RaiseAppParams) -> bool {
        let app_of = |d: &Desktop, f: NodeId| d.apps.session_app(d.apps.window_of(f)?);
        if self.top_window().and_then(|f| app_of(self, f)).as_ref() != Some(&p.asker) {
            return false;
        }
        let frame = self.scene.top_level().iter().rev().copied().find(|&f| {
            app_of(self, f).as_ref() == Some(&p.app)
                && !self.apps.is_floating(f)
                && !wm::is_desktop_widget(&self.scene, f)
        });
        let Some(frame) = frame else { return false };
        self.bring_forward(frame);
        true
    }

    /// Close the windows whose apps ran out of time at `now`.
    pub(super) fn close_overdue(&mut self, now: Instant) {
        let due: Vec<u64> = self.closing.iter().filter(|(_, c)| now >= c.until).map(|(w, _)| *w).collect();
        for window in due {
            self.closing.remove(&window);
            let Some(request) = self.apps.request_of(window) else { continue };
            let app = self.apps.session_app(window);
            log::warn!(
                "apps: {} didn't answer, so window {window} is closed",
                app.as_deref().unwrap_or("an app")
            );
            self.outbox.push(Out::Respond { id: request, result: Ok(Value::Null) });
            self.close_settled(window, CloseOutcome::Timeout);
            self.window_ended(request);
            if let Some(app) = app
                && self.apps.frame_of_app(&app).is_none()
            {
                log::warn!("apps: {app} has no window left, so it's ended");
                self.request(
                    None,
                    protocol::session::SERVICE,
                    protocol::session::method::STOP,
                    json!({"app": app}),
                );
            }
        }
    }

    /// Asking to close window `window` ended in `how`: tell the scripts that asked.
    fn close_settled(&mut self, window: u64, how: CloseOutcome) {
        for mut asked in std::mem::take(&mut self.asked_closes) {
            asked.settle(window, how);
            if asked.waiting() {
                self.asked_closes.push(asked);
            } else {
                self.outbox.push(Out::Respond { id: asked.id, result: Ok(asked.answer()) });
            }
        }
    }

    /// When [`Desktop::close_overdue`] next has something to do.
    pub(super) fn next_overdue(&self) -> Option<Instant> {
        self.closing.values().map(|c| c.until).min()
    }

    /// App request `request` ended, and with it the window it opened, if any.
    pub(super) fn window_ended(&mut self, request: u64) {
        // A window shown leaves a ghost that fades and shrinks away, its
        // app gone or not (it crashed, or was killed).
        let frame = self.apps.frame_of_request(request);
        if let Some(w) = frame.and_then(|f| self.apps.window_of(f)) {
            self.close_settled(w, CloseOutcome::Done);
        }
        if let Some(app) = frame.and_then(|f| self.apps.session_app(self.apps.window_of(f)?)) {
            self.returning.closed(&app);
        }
        let ghost = frame.is_some_and(|f| wm::is_window(&self.scene, f) && self.scene.ghost(f));
        if !self.apps.close_request(&mut self.scene, request) {
            return;
        }
        log::info!("apps: closed a window (request {request} ended)");
        if let Some(f) = frame {
            self.revealing.remove(&f);
            self.spill_snow_cap(f);
            if ghost {
                let a = crate::winanim::close(self.scene.reduce_motion());
                self.scene.animate_window(f, a);
            }
        }
        let apps = &self.apps;
        self.closing.retain(|w, _| apps.frame_of(*w).is_some());
        self.forget_gone();
        self.inspect_chosen();
        self.mark_active();
    }
}
