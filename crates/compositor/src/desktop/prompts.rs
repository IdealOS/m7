//! Permission prompts, and the compositor's own questions and notes (Shut Down,
//! an app's About).

use super::*;

impl Desktop {
    /// Show the first waiting prompt, or take the layer down if none is.
    pub(super) fn show_prompt(&mut self) {
        self.scene.apply(SceneOp::Destroy { id: prompt::PROMPT });
        self.shown_prompt = None;
        let Some(ask) = self.prompts.front() else { return };
        let text = match ask {
            Ask::Perm { params, .. } => prompt::Text::app(params),
            Ask::Viewer { address, .. } => prompt::Text::viewer(address),
            // session turns the power off on a device (Linux), not on a Mac.
            Ask::ShutDown => prompt::Text::shut_down(cfg!(target_os = "linux")),
            Ask::About { name, app, version } => {
                prompt::Text::about(name, app.as_deref(), version.as_deref())
            }
        };
        // A note with only OK has the focus on it.
        let focused = self.allow_focused || text.deny.is_empty();
        let (w, h) = self.seat.bounds();
        let (ops, shown) = prompt::ops(&text, w, h, focused);
        self.close_menu();
        self.drag = None;
        self.wm.pointer_up();
        self.scene.apply_all(ops);
        self.shown_prompt = Some(shown);
        self.restack();
    }

    /// Answer the shown prompt and move on to the next.
    pub(super) fn answer_prompt(&mut self, choice: prompt::Choice) {
        let Some(ask) = self.prompts.pop_front() else { return };
        let allow = choice == prompt::Choice::Allow;
        match ask {
            Ask::Perm { id, params } => {
                log::info!(
                    "prompt: the user {} {}",
                    if allow { "allowed" } else { "turned down" },
                    params.app
                );
                self.outbox.push(Out::Respond { id, result: Ok(json!({"allow": allow})) });
            }
            Ask::Viewer { id, .. } => self.sharing.answer(id, allow, Instant::now(), &mut self.outbox),
            Ask::ShutDown if allow => {
                log::info!("desktop: shutting down, from the Apps menu");
                self.request(
                    None,
                    protocol::session::SERVICE,
                    protocol::session::method::SHUTDOWN,
                    Value::Null,
                );
            }
            Ask::ShutDown | Ask::About { .. } => {}
        }
        self.allow_focused = false;
        self.show_prompt();
    }

    /// Queue a prompt, showing it if nothing else is up.
    pub(super) fn ask(&mut self, ask: Ask) {
        self.prompts.push_back(ask);
        if self.prompts.len() == 1 {
            self.show_prompt();
        }
    }

    /// Take back the prompts `which` picks, unanswered; if one was showing, show
    /// the next.
    pub(super) fn withdraw_prompt(&mut self, which: impl Fn(&Ask) -> bool) {
        let first = self.prompts.front().is_some_and(&which);
        self.prompts.retain(|a| !which(a));
        if first {
            self.allow_focused = false;
            self.show_prompt();
        }
    }

    /// Input while a prompt is up: it goes to the prompt alone.
    pub(super) fn prompt_input(&mut self, input: Input) -> Effect {
        match input {
            // The pointer moves (no window drag is going on), but nothing under the
            // prompt hears it.
            Input::Motion { .. } | Input::MotionTo { .. } => {
                self.seat.handle(input, &mut self.scene, &mut self.wm)
            }
            Input::Button { pressed: true } => {
                let (x, y) = self.seat.cursor();
                if let Some(choice) = self.shown_prompt.and_then(|s| s.hit(x, y)) {
                    self.answer_prompt(choice);
                }
                Effect::default()
            }
            Input::Key { key, .. } => {
                match key {
                    Key::Escape => self.answer_prompt(prompt::Choice::Deny),
                    Key::Tab | Key::Left | Key::Right => {
                        self.allow_focused = !self.allow_focused;
                        self.show_prompt();
                    }
                    Key::Enter | Key::Char(' ') => {
                        let choice =
                            if self.allow_focused { prompt::Choice::Allow } else { prompt::Choice::Deny };
                        self.answer_prompt(choice);
                    }
                    _ => {}
                }
                Effect::default()
            }
            Input::Button { pressed: false }
            | Input::Secondary { .. }
            | Input::Scroll { .. }
            | Input::Pinch { .. }
            | Input::Shortcut(_)
            | Input::Modifiers(_) // handled before the prompt
            | Input::Media(_) => Effect::default(),
        }
    }
}
