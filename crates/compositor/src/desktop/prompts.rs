//! Permission prompts, the print dialog, and the compositor's own questions and notes (Shut Down,
//! an app's About).

use protocol::keymap::{Action, ActionKind, Standard};

use super::*;
use protocol::passwords as pw;
use protocol::scene::AskPrintResult;

/// `s` with its first letter in capitals.
fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

impl Desktop {
    /// Show the first waiting prompt, or take the layer down if none is.
    pub(super) fn show_prompt(&mut self) {
        self.scene.apply(SceneOp::Destroy { id: prompt::PROMPT });
        self.scene.apply(SceneOp::Destroy { id: prompt::PROMPT_LIST });
        self.shown_prompt = None;
        let Some(ask) = self.prompts.front() else { return };
        let (w, h) = self.seat.bounds();
        if let Ask::Print { dialog, .. } = ask {
            let ops = dialog.ops(w, h);
            return self.put_up(ops);
        }
        let text = match ask {
            Ask::Print { .. } => unreachable!("shown above"),
            Ask::Perm { params, .. } => prompt::Text::app(params),
            Ask::Computer { params, .. } => prompt::Text::computer(params),
            Ask::Viewer { address, .. } => prompt::Text::viewer(address),
            Ask::Restart => prompt::Text::restart(),
            Ask::LowBattery { percent } => prompt::Text::low_battery(*percent),
            Ask::EmptyBattery => prompt::Text::empty_battery(),
            // session turns the power off on a device (Linux), not on a Mac.
            Ask::ShutDown => prompt::Text::shut_down(cfg!(target_os = "linux")),
            Ask::About { name, app, version } => {
                prompt::Text::about(name, app.as_deref(), version.as_deref())
            }
            Ask::Passphrase(p) => prompt::Text::passphrase(
                &p.who,
                match (p.reset, p.setup) {
                    (true, _) => prompt::Vault::Reset { words: p.fields[0].as_str().to_owned() },
                    (false, true) => prompt::Vault::SetUp,
                    (false, false) => prompt::Vault::Unlock,
                },
                [p.fields[0].chars(), p.fields[1].chars(), p.fields[2].chars()],
                std::array::from_fn(|i| p.shown[i].then(|| p.fields[i].as_str().to_owned())),
                p.focus,
                p.status.clone(),
                p.can_reset,
            ),
        };
        // A note with only OK has the focus on it.
        let focused = self.allow_focused || text.deny.is_empty();
        let (ops, shown) = prompt::ops(&text, w, h, focused);
        self.put_up(ops);
        self.shown_prompt = Some(shown);
    }

    /// Show a prompt's `ops` over everything.
    fn put_up(&mut self, ops: Vec<SceneOp>) {
        self.close_menu();
        self.drag = None;
        self.wm.pointer_up();
        self.scene.apply_all(ops);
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
            Ask::Computer { id, .. } => {
                self.outbox.push(Out::Respond { id, result: Ok(json!({"allow": allow})) });
            }
            Ask::Viewer { id, .. } => self.sharing.answer(id, allow, Instant::now(), &mut self.outbox),
            Ask::Restart | Ask::ShutDown if allow => {
                use protocol::session::{SERVICE, method};
                let restart = matches!(ask, Ask::Restart);
                let (doing, method) = if restart {
                    ("restarting", method::RESTART)
                } else {
                    ("shutting down", method::SHUTDOWN)
                };
                log::info!("desktop: {doing}, from the Apps menu");
                self.request(None, SERVICE, method, Value::Null);
            }
            // Only Cancel (or Escape) answers a passphrase prompt here.
            Ask::Passphrase(p) => {
                self.outbox.push(Out::Respond { id: p.id, result: Ok(json!({"unlocked": false})) });
            }
            // Printing and saving are answered with what was chosen, in `print_act`.
            Ask::Print { id, .. } => {
                let nothing = AskPrintResult::default();
                self.outbox.push(Out::Respond { id, result: Ok(json!(nothing)) });
            }
            Ask::Restart | Ask::ShutDown | Ask::About { .. } | Ask::LowBattery { .. } | Ask::EmptyBattery => {
            }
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

    /// Show a prompt ahead of any others, which wait.
    pub(super) fn ask_first(&mut self, ask: Ask) {
        self.prompts.push_front(ask);
        self.allow_focused = false;
        self.show_prompt();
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
        let p = Passphrase {
            id,
            who,
            setup,
            reset: false,
            can_reset: None,
            fields: Default::default(),
            shown: Default::default(),
            focus: 0,
            status: None,
            busy: false,
        };
        self.ask(Ask::Passphrase(Box::new(p)));
        self.request(Some(Pending::Vault { id }), pw::SERVICE, pw::method::STATUS, Value::Null);
    }

    /// passwordsd said whether the recovery code can reset the passphrase that request
    /// `id` asks for.
    pub(super) fn vault_status(&mut self, id: u64, result: Result<Value, BusError>) {
        let status = result.ok().and_then(|v| serde_json::from_value::<pw::VaultStatus>(v).ok());
        let prompt = self.prompts.iter_mut().find_map(|a| match a {
            Ask::Passphrase(p) if p.id == id => Some(p),
            _ => None,
        });
        if let (Some(p), Some(status)) = (prompt, status) {
            p.can_reset = Some(status.can_reset);
            if self.shown_passphrase().is_some_and(|p| p.id == id) {
                self.show_prompt();
            }
        }
    }

    /// The passphrase prompt being shown, if that's what's in front.
    fn shown_passphrase(&mut self) -> Option<&mut Passphrase> {
        match self.prompts.front_mut() {
            Some(Ask::Passphrase(p)) => Some(p),
            _ => None,
        }
    }

    /// Input for the passphrase prompt in front.
    fn passphrase_input(&mut self, input: PromptInput) {
        let Some(p) = self.shown_passphrase() else { return };
        let busy = p.busy;
        let mut submit = false;
        let mut cancel = false;
        let mut forgot = false;
        match input {
            PromptInput::Other(Input::Button { pressed: true }) => {
                let (x, y) = self.seat.cursor();
                match self.shown_prompt.and_then(|s| s.hit(x, y)) {
                    Some(prompt::Choice::Allow) => submit = true,
                    Some(prompt::Choice::Deny) => cancel = true,
                    Some(prompt::Choice::Other) => forgot = true,
                    Some(prompt::Choice::Field(i)) => {
                        if let Some(p) = self.shown_passphrase() {
                            p.focus = i;
                        }
                    }
                    Some(prompt::Choice::Show(i)) => {
                        if let Some(p) = self.shown_passphrase() {
                            p.shown[i] = !p.shown[i];
                            p.focus = i;
                        }
                    }
                    None => return,
                }
            }
            PromptInput::Act(Standard::Cancel) => cancel = true,
            PromptInput::Act(_) | PromptInput::Key(..) if !busy => {
                let p = self.shown_passphrase().expect("checked above");
                let fields = match (p.reset, p.setup) {
                    (true, _) => 3,
                    (false, true) => 2,
                    (false, false) => 1,
                };
                let can_forget = fields == 1 && p.can_reset == Some(true);
                let stops = fields + usize::from(can_forget);
                let (key, typing) = match input {
                    PromptInput::Act(Standard::NextControl) => {
                        p.focus = (p.focus + 1) % stops;
                        self.show_prompt();
                        return;
                    }
                    PromptInput::Act(Standard::PreviousControl) => {
                        p.focus = (p.focus + stops - 1) % stops;
                        self.show_prompt();
                        return;
                    }
                    PromptInput::Act(Standard::ActivateControl) => (Key::Enter, Typing::default()),
                    PromptInput::Key(key, typing) => (key, typing),
                    _ => return,
                };
                match key {
                    Key::Enter | Key::Char(' ') if p.focus == fields => forgot = true,
                    Key::Enter if p.focus + 1 < fields => p.focus += 1,
                    Key::Enter => submit = true,
                    _ if p.focus == fields => return,
                    Key::Backspace => p.fields[p.focus].pop(),
                    Key::Char(c) if !typing.command && !c.is_control() => {
                        if p.fields[p.focus].as_str().len() < protocol::passwords::MAX_PASSPHRASE_BYTES {
                            p.fields[p.focus].push(c);
                        }
                    }
                    _ => return,
                }
            }
            _ => return,
        }
        if cancel {
            self.answer_prompt(prompt::Choice::Deny);
        } else if forgot && !busy {
            if let Some(p) = self.shown_passphrase() {
                p.fields[0].clear();
                p.shown = Default::default();
                (p.reset, p.focus, p.status) = (true, 0, None);
            }
            self.show_prompt();
        } else if submit && !busy {
            self.submit_passphrase();
        } else {
            self.show_prompt();
        }
    }

    /// Check what was typed and hand it to passwordsd.
    fn submit_passphrase(&mut self) {
        let Some(p) = self.shown_passphrase() else { return };
        // The field with the passphrase; a new one is typed again in the next.
        let at = usize::from(p.reset);
        let choosing = p.setup || p.reset;
        // What's wrong, and the field to fix it in.
        let problem = if p.reset && p.fields[0].chars() == 0 {
            Some(("Type your recovery code first.".to_owned(), 0))
        } else if p.fields[at].chars() == 0 {
            Some(("Type the passphrase first.".to_owned(), at))
        } else if choosing && p.fields[at].chars() < pw::MIN_PASSPHRASE_CHARS {
            Some((format!("It needs at least {} characters.", pw::MIN_PASSPHRASE_CHARS), at))
        } else if choosing && p.fields[at].as_str() != p.fields[at + 1].as_str() {
            Some(("The two don't match. Type it again.".to_owned(), at + 1))
        } else {
            None
        };
        if let Some((problem, fix)) = problem {
            if choosing && p.fields[at].as_str() != p.fields[at + 1].as_str() {
                p.fields[at + 1].clear();
            }
            p.focus = fix;
            p.status = Some((problem, true));
            return self.show_prompt();
        }
        p.busy = true;
        let (doing, method) = match (p.reset, p.setup) {
            (true, _) => ("Resetting…", pw::method::RESET_PASSPHRASE),
            (false, true) => ("Setting up…", pw::method::SETUP),
            (false, false) => ("Unlocking…", pw::method::UNLOCK),
        };
        p.status = Some((doing.into(), false));
        let id = p.id;
        let params = if p.reset {
            json!({"recovery_code": p.fields[0].as_str(), "new": p.fields[1].as_str()})
        } else {
            json!({"passphrase": p.fields[0].as_str()})
        };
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
                p.focus = 0;
                // A mistyped word is easier to fix than to type all twelve again.
                if !p.reset {
                    p.fields.iter_mut().for_each(Secret::clear);
                    p.shown = Default::default();
                }
                let why = match e.code.as_str() {
                    pw::code::WRONG_PASSPHRASE => {
                        "That passphrase didn't open the vault. Try again.".to_owned()
                    }
                    pw::code::TRY_LATER | pw::code::WRONG_CODE => format!("{}.", capitalized(&e.message)),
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

    /// Show the print dialog for `ask_print` request `id`, and look for printers.
    pub(super) fn ask_print(&mut self, id: u64, what: protocol::scene::AskPrintParams) {
        self.ask(Ask::Print { id, dialog: Box::new(printing::Dialog::new(what)) });
        let (to, method) = (protocol::print::SERVICE, protocol::print::method::PRINTERS);
        self.request(Some(Pending::Printers { id }), to, method, Value::Null);
    }

    /// `print` answered what the dialog of `ask_print` request `id` asked, if it's still
    /// there (it may be waiting behind another prompt).
    pub(super) fn print_answered(
        &mut self,
        id: u64,
        take: impl FnOnce(&mut printing::Dialog) -> printing::Act,
    ) {
        let dialog = self.prompts.iter_mut().find_map(|a| match a {
            Ask::Print { id: of, dialog } if *of == id => Some(dialog),
            _ => None,
        });
        if let Some(dialog) = dialog {
            let act = take(dialog);
            self.print_act(id, act);
        }
    }

    /// Do what an input to the print dialog of request `id` came to.
    fn print_act(&mut self, id: u64, act: printing::Act) {
        use printing::Act;
        match act {
            Act::Nothing => {}
            Act::Redraw => self.show_prompt(),
            Act::Ask(printer) => {
                let (to, method) = (protocol::print::SERVICE, protocol::print::method::PRINTER);
                let params = json!({ "printer": printer });
                self.request(Some(Pending::Printer { id, printer }), to, method, params);
                self.show_prompt();
            }
            Act::Cancel => self.answer_prompt(prompt::Choice::Deny),
            Act::Print(chosen) => {
                log::info!("prompt: the user is printing on {}", chosen.printer);
                self.print_chosen(id, AskPrintResult { chosen: Some(chosen), ..AskPrintResult::default() });
            }
            Act::Save(save) => {
                log::info!("prompt: the user is saving a PDF");
                self.print_chosen(id, AskPrintResult { save: Some(save), ..AskPrintResult::default() });
            }
        }
    }

    /// The print dialog in front, of request `id`, is done with.
    fn print_chosen(&mut self, id: u64, answer: AskPrintResult) {
        self.prompts.pop_front();
        self.outbox.push(Out::Respond { id, result: Ok(json!(answer)) });
        self.show_prompt();
    }

    /// Input while the print dialog is in front.
    fn print_input(&mut self, input: PromptInput) {
        let (screen, at) = (self.seat.bounds(), self.seat.cursor());
        let Some(Ask::Print { id, dialog }) = self.prompts.front_mut() else { return };
        let act = match input {
            PromptInput::Act(action) => dialog.act(action),
            PromptInput::Key(key, typing) if !typing.command => dialog.key(key),
            PromptInput::Other(Input::Motion { .. } | Input::MotionTo { .. }) => dialog.hover(screen, at),
            PromptInput::Other(Input::Button { pressed: true }) => dialog.press(screen, at),
            PromptInput::Other(Input::Scroll { dy, .. }) => dialog.scroll(dy),
            _ => printing::Act::Nothing,
        };
        let id = *id;
        self.print_act(id, act);
    }

    /// Input while a prompt is up: it goes to the prompt alone. A key that moves
    /// the focus or cancels is that action, whichever key it is.
    pub(super) fn prompt_input(&mut self, input: Input) -> Effect {
        // The pointer moves (no window drag is going on), but nothing under the
        // prompt hears it.
        let mut effect = Effect::default();
        if matches!(input, Input::Motion { .. } | Input::MotionTo { .. }) {
            effect = self.seat.handle(input, &mut self.scene, &mut self.wm);
        }
        let input = match input {
            Input::Key { key, mods } => match self.global_action(&self.chord(key, mods)) {
                Some(Action::Standard(a)) if a.kind() == ActionKind::Navigation => PromptInput::Act(a),
                _ => PromptInput::Key(key, mods.typing(self.mod_keys)),
            },
            other => PromptInput::Other(other),
        };
        self.prompt_takes(input);
        effect
    }

    /// Give the prompt in front `input`.
    fn prompt_takes(&mut self, input: PromptInput) {
        if self.shown_passphrase().is_some() {
            self.passphrase_input(input);
            return;
        }
        if matches!(self.prompts.front(), Some(Ask::Print { .. })) {
            self.print_input(input);
            return;
        }
        match input {
            PromptInput::Act(Standard::Cancel) => self.answer_prompt(prompt::Choice::Deny),
            PromptInput::Act(Standard::NextControl | Standard::PreviousControl)
            | PromptInput::Key(Key::Left | Key::Right, _) => {
                self.allow_focused = !self.allow_focused;
                self.show_prompt();
            }
            PromptInput::Act(Standard::ActivateControl)
            | PromptInput::Key(Key::Enter | Key::Char(' '), _) => {
                let choice = if self.allow_focused { prompt::Choice::Allow } else { prompt::Choice::Deny };
                self.answer_prompt(choice);
            }
            PromptInput::Other(Input::Button { pressed: true }) => {
                let (x, y) = self.seat.cursor();
                match self.shown_prompt.and_then(|s| s.hit(x, y)) {
                    Some(prompt::Choice::Field(_) | prompt::Choice::Other) | None => {}
                    Some(choice) => self.answer_prompt(choice),
                }
            }
            _ => {}
        }
    }
}

/// What a prompt is given: an action that moves through it, a key typed, or the
/// pointer.
enum PromptInput {
    Act(Standard),
    Key(Key, Typing),
    Other(Input),
}
