//! Another computer's mouse and keyboard, as if they were plugged in here
//! (`control_start` and `control_input`, #1284).
//!
//! Only the `computers` service may: it takes input from computers the user paired,
//! and the network never reaches this. One computer is in control at a time, for as
//! long as its streamed `control_start` is open. The top bar says so meanwhile, and
//! pressing that ends it. However it ends, the keys and buttons the computer held
//! are let go, so a dropped connection leaves nothing stuck.
//!
//! While it moves the pointer here, a strip marks the edge that leads back to it. When
//! it takes the pointer back, none is shown here until this one's own mouse moves.
//!
//! What waits for the person at the screen, a permission prompt or a passphrase,
//! takes no presses and no keys from it.

use protocol::scene::{ControlEvent, ControlInputParams, ControlState, MAX_CONTROL_EVENTS};

use super::*;
use crate::input::Mods;
use crate::shell::WAY_BACK_W;

/// The computer in control.
pub(super) struct Control {
    /// Its `control_start`.
    id: u64,
    /// The keys and buttons it holds.
    keys: Vec<Key>,
    primary: bool,
    secondary: bool,
    mods: Mods,
    /// It has brought its pointer here. It also takes control for a moment as it
    /// connects, to learn whether it may.
    came: bool,
}

#[cfg(test)]
impl Control {
    /// How many keys it holds, and whether the primary button.
    pub(super) fn held(&self) -> (usize, bool) {
        (self.keys.len(), self.primary)
    }
}

impl Desktop {
    /// Whether another computer is in control.
    pub(super) fn controlled(&self) -> bool {
        self.control.is_some()
    }

    fn only_computers(from: &Sender) -> Result<(), BusError> {
        if *from == Sender::Service(protocol::computers::SERVICE.into()) {
            return Ok(());
        }
        Err(BusError {
            code: protocol::bus::code::PERMISSION_DENIED.into(),
            message: "only the computers service may control the pointer and keyboard".into(),
        })
    }

    /// `control_start` (streamed request `id`): the state now, then input until it's
    /// cancelled or the user stops it. A computer already in control gives way.
    pub(super) fn start_control(&mut self, id: u64, from: &Sender) {
        if let Err(e) = Self::only_computers(from) {
            return self.outbox.push(Out::Respond { id, result: Err(e) });
        }
        self.stop_control();
        self.control = Some(Control {
            id,
            keys: Vec::new(),
            primary: false,
            secondary: false,
            mods: Mods::default(),
            came: false,
        });
        log::info!("desktop: another computer is in control");
        let data = serde_json::to_value(self.control_state()).expect("serializes");
        self.outbox.push(Out::Part { id, data });
        self.show_sharing();
    }

    /// End control and tell the computer so, if one has it.
    pub(super) fn stop_control(&mut self) {
        if let Some(id) = self.control.as_ref().map(|c| c.id) {
            self.end_control(id);
            self.outbox.push(Out::Respond { id, result: Ok(Value::Null) });
        }
    }

    /// Let go of what the computer whose `control_start` is `id` held. False if it
    /// isn't in control.
    pub(super) fn end_control(&mut self, id: u64) -> bool {
        let Some(c) = self.control.take_if(|c| c.id == id) else { return false };
        log::info!("desktop: no computer is in control now");
        for key in c.keys {
            self.feed(Input::KeyUp { key });
        }
        if c.primary {
            self.feed(Input::Button { pressed: false });
        }
        if c.secondary {
            self.feed(Input::Secondary { pressed: false });
        }
        if c.mods != Mods::default() {
            self.feed(Input::Modifiers(Mods::default()));
        }
        if c.came {
            self.pointer_away = true;
            shell::set_way_back(&mut self.scene, None);
        }
        self.show_sharing();
        true
    }

    /// `control_input`: the events, as if made here, and where that leaves the pointer.
    pub(super) fn control_input(&mut self, from: &Sender, params: Value) -> Result<Value, BusError> {
        let bad = |message: String| BusError { code: protocol::bus::code::BAD_REQUEST.into(), message };
        Self::only_computers(from)?;
        let p: ControlInputParams =
            serde_json::from_value(params).map_err(|e| bad(format!("bad params: {e}")))?;
        if self.control.as_ref().is_none_or(|c| c.id != p.control) {
            return Err(BusError {
                code: protocol::bus::code::PERMISSION_DENIED.into(),
                message: "that computer isn't in control".into(),
            });
        }
        if p.events.len() > MAX_CONTROL_EVENTS {
            return Err(bad(format!("at most {MAX_CONTROL_EVENTS} events a request")));
        }
        // Read them all first, so a bad one leaves nothing half done.
        let mut inputs = p.events.iter().map(read).collect::<Result<Vec<_>, _>>().map_err(bad)?;
        // What came while a frame was drawn costs one hover, as a mouse's own moves do.
        self.seat.coalesce(&mut inputs);
        crate::input::merge_scrolls(&mut inputs);
        for input in inputs {
            self.control_one(input);
            // The top bar was pressed: the rest is for nobody.
            if self.control.is_none() {
                break;
            }
        }
        Ok(serde_json::to_value(self.control_state()).expect("serializes"))
    }

    fn control_one(&mut self, input: Input) {
        let waiting = !self.prompts.is_empty();
        let Some(c) = &mut self.control else { return };
        let input = match input {
            // A press here must be the person's at the screen.
            Input::Key { .. } | Input::Button { pressed: true } | Input::Secondary { pressed: true }
                if waiting =>
            {
                return;
            }
            Input::Key { key, .. } => {
                if !c.keys.contains(&key) {
                    c.keys.push(key);
                }
                Input::Key { key, mods: c.mods }
            }
            // Only what it held is let go: the person here may hold the same.
            Input::KeyUp { key } => {
                let Some(i) = c.keys.iter().position(|k| *k == key) else { return };
                c.keys.remove(i);
                input
            }
            Input::Button { pressed } => {
                if !pressed && !c.primary {
                    return;
                }
                c.primary = pressed;
                input
            }
            Input::Secondary { pressed } => {
                if !pressed && !c.secondary {
                    return;
                }
                c.secondary = pressed;
                input
            }
            Input::Modifiers(mods) => {
                c.mods = mods;
                input
            }
            // It comes in at an edge, which is the one that leads back.
            Input::MotionTo { x, y } if !c.came => {
                c.came = true;
                let strip = way_back((x, y), self.seat.bounds());
                shell::set_way_back(&mut self.scene, strip);
                input
            }
            input => input,
        };
        self.feed(input);
    }

    /// The pointer is somewhere to be seen again, if `input` is a pointer's.
    pub(super) fn pointer_used(&mut self, input: &Input) {
        if matches!(
            input,
            Input::Motion { .. }
                | Input::MotionTo { .. }
                | Input::Button { .. }
                | Input::Secondary { .. }
                | Input::Scroll { .. }
                | Input::Pinch { .. }
        ) {
            self.pointer_away = false;
        }
    }

    /// Handle `input`, keeping what it sends for when this call is answered.
    fn feed(&mut self, input: Input) {
        let mut sent = std::mem::take(&mut self.outbox);
        sent.extend(self.input(input).1);
        self.outbox = sent;
    }

    fn control_state(&self) -> ControlState {
        let control = self.control.as_ref().map_or(0, |c| c.id);
        let ((x, y), (w, h)) = (self.seat.cursor(), self.seat.bounds());
        ControlState { control, x, y, w, h, prompt: !self.prompts.is_empty() }
    }
}

/// The strip along the edge of a `w` by `h` screen that a pointer came in at, if `(x, y)`
/// is at one. In a corner, where it could be either, the side.
fn way_back((x, y): (f32, f32), (w, h): (f32, f32)) -> Option<Rect> {
    let t = WAY_BACK_W;
    Some(match () {
        () if x <= 0.5 => Rect { x: 0.0, y: 0.0, w: t, h },
        () if x >= w - 1.5 => Rect { x: w - t, y: 0.0, w: t, h },
        () if y <= 0.5 => Rect { x: 0.0, y: 0.0, w, h: t },
        () if y >= h - 1.5 => Rect { x: 0.0, y: h - t, w, h: t },
        () => return None,
    })
}

/// What an event stands for. A key's modifiers are filled in from what's held.
fn read(e: &ControlEvent) -> Result<Input, String> {
    let real = |n: f32| if n.is_finite() { Ok(n) } else { Err("a distance that isn't a number".to_owned()) };
    Ok(match e {
        ControlEvent::Move { x, y } => Input::MotionTo { x: real(*x)?, y: real(*y)? },
        ControlEvent::Motion { dx, dy } => Input::Motion { dx: real(*dx)?, dy: real(*dy)? },
        ControlEvent::Button { button, pressed } => crate::injected::press(*button, *pressed),
        ControlEvent::Scroll { dx, dy } => Input::Scroll { dx: real(*dx)?, dy: real(*dy)? },
        ControlEvent::Key { key, pressed: true } => {
            Input::Key { key: crate::injected::named(key)?, mods: Mods::default() }
        }
        ControlEvent::Key { key, pressed: false } => Input::KeyUp { key: crate::injected::named(key)? },
        ControlEvent::Mods(mods) => Input::Modifiers(crate::injected::mods_of(Some(*mods))),
    })
}
