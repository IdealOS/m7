//! Permission prompts, and the compositor's own questions and notes (Shut Down,
//! an app's About).

use super::*;
use protocol::passwords as pw;

/// `s` with its first letter in capitals.
fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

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
            Ask::Passphrase(p) => prompt::Text::passphrase(
                &p.who,
                p.setup,
                [p.fields[0].chars(), p.fields[1].chars()],
                p.focus,
                p.status.clone(),
            ),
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
            // Only Cancel (or Escape) answers a passphrase prompt here.
            Ask::Passphrase(p) => {
                self.outbox.push(Out::Respond { id: p.id, result: Ok(json!({"unlocked": false})) });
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

    /// Ask for the vault's passphrase for `ask_passphrase` request `id`.
    pub(super) fn ask_passphrase(&mut self, id: u64, who: String, setup: bool) {
        let p =
            Passphrase { id, who, setup, fields: Default::default(), focus: 0, status: None, busy: false };
        self.ask(Ask::Passphrase(Box::new(p)));
    }

    /// The passphrase prompt being shown, if that's what's in front.
    fn shown_passphrase(&mut self) -> Option<&mut Passphrase> {
        match self.prompts.front_mut() {
            Some(Ask::Passphrase(p)) => Some(p),
            _ => None,
        }
    }

    /// Typing into the passphrase prompt in front.
    fn passphrase_input(&mut self, input: Input) -> Effect {
        let Some(p) = self.shown_passphrase() else { return Effect::default() };
        let busy = p.busy;
        let mut submit = false;
        let mut cancel = false;
        match input {
            Input::Motion { .. } | Input::MotionTo { .. } => {
                return self.seat.handle(input, &mut self.scene, &mut self.wm);
            }
            Input::Button { pressed: true } => {
                let (x, y) = self.seat.cursor();
                match self.shown_prompt.and_then(|s| s.hit(x, y)) {
                    Some(prompt::Choice::Allow) => submit = true,
                    Some(prompt::Choice::Deny) => cancel = true,
                    Some(prompt::Choice::Field(i)) => {
                        if let Some(p) = self.shown_passphrase() {
                            p.focus = i;
                        }
                    }
                    None => return Effect::default(),
                }
            }
            Input::Key { key: Key::Escape, .. } => cancel = true,
            Input::Key { key, mods } if !busy => {
                let p = self.shown_passphrase().expect("checked above");
                let count = if p.setup { 2 } else { 1 };
                match key {
                    Key::Enter if p.setup && p.focus == 0 => p.focus = 1,
                    Key::Enter => submit = true,
                    Key::Tab => p.focus = (p.focus + 1) % count,
                    Key::Backspace => p.fields[p.focus].pop(),
                    Key::Char(c) if !mods.ctrl && !mods.logo && !c.is_control() => {
                        if p.fields[p.focus].as_str().len() < protocol::passwords::MAX_PASSPHRASE_BYTES {
                            p.fields[p.focus].push(c);
                        }
                    }
                    _ => return Effect::default(),
                }
            }
            _ => return Effect::default(),
        }
        if cancel {
            self.answer_prompt(prompt::Choice::Deny);
        } else if submit && !busy {
            self.submit_passphrase();
        } else {
            self.show_prompt();
        }
        Effect::default()
    }

    /// Check what was typed and hand it to passwordsd.
    fn submit_passphrase(&mut self) {
        let Some(p) = self.shown_passphrase() else { return };
        let problem = if p.fields[0].chars() == 0 {
            Some("Type the passphrase first.".to_owned())
        } else if p.setup && p.fields[0].chars() < protocol::passwords::MIN_PASSPHRASE_CHARS {
            Some(format!("It needs at least {} characters.", protocol::passwords::MIN_PASSPHRASE_CHARS))
        } else if p.setup && p.fields[0].as_str() != p.fields[1].as_str() {
            Some("The two don't match. Type it again.".to_owned())
        } else {
            None
        };
        if let Some(problem) = problem {
            if p.setup && p.fields[0].as_str() != p.fields[1].as_str() {
                p.fields[1].clear();
                p.focus = 1;
            }
            p.status = Some((problem, true));
            return self.show_prompt();
        }
        p.busy = true;
        p.status = Some((if p.setup { "Setting up…" } else { "Unlocking…" }.into(), false));
        let (id, method) = (p.id, if p.setup { pw::method::SETUP } else { pw::method::UNLOCK });
        let params = json!({"passphrase": p.fields[0].as_str()});
        self.request(Some(Pending::Passphrase { id }), pw::SERVICE, method, params);
        self.show_prompt();
    }

    /// passwordsd answered the passphrase `ask_passphrase` request `id` gave it.
    pub(super) fn passphrase_answered(&mut self, id: u64, result: Result<Value, BusError>) {
        let Some(p) = self.shown_passphrase().filter(|p| p.id == id) else {
            // Cancelled meanwhile: it was answered already.
            return;
        };
        match result {
            Ok(_) => {
                log::info!("prompt: the password vault is unlocked");
                self.prompts.pop_front();
                self.outbox.push(Out::Respond { id, result: Ok(json!({"unlocked": true})) });
                self.allow_focused = false;
                self.show_prompt();
            }
            Err(e) => {
                p.busy = false;
                p.fields[0].clear();
                p.fields[1].clear();
                p.focus = 0;
                let why = match e.code.as_str() {
                    pw::code::WRONG_PASSPHRASE => {
                        "That passphrase didn't open the vault. Try again.".to_owned()
                    }
                    pw::code::TRY_LATER => format!("{}.", capitalized(&e.message)),
                    pw::code::ALREADY_SET_UP => "The vault already has a passphrase.".to_owned(),
                    pw::code::NOT_SET_UP => "The vault has no passphrase yet.".to_owned(),
                    protocol::bus::code::NO_SUCH_SERVICE => "The password vault isn't running.".to_owned(),
                    _ => format!("It didn't work: {}", e.message),
                };
                p.status = Some((why, true));
                self.show_prompt();
            }
        }
    }

    /// Input while a prompt is up: it goes to the prompt alone.
    pub(super) fn prompt_input(&mut self, input: Input) -> Effect {
        if self.shown_passphrase().is_some() {
            return self.passphrase_input(input);
        }
        match input {
            // The pointer moves (no window drag is going on), but nothing under the
            // prompt hears it.
            Input::Motion { .. } | Input::MotionTo { .. } => {
                self.seat.handle(input, &mut self.scene, &mut self.wm)
            }
            Input::Button { pressed: true } => {
                let (x, y) = self.seat.cursor();
                match self.shown_prompt.and_then(|s| s.hit(x, y)) {
                    Some(prompt::Choice::Field(_)) | None => {}
                    Some(choice) => self.answer_prompt(choice),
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
