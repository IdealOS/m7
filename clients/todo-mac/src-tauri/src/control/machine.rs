//! Where the Mac's mouse and keyboard go: to the Mac, or to the device. This only
//! decides. It touches no event, socket or cursor, so all of it can be tested.
//!
//! [`crate::control::mac`] shows it each event and does as the [`Verdict`] says, and
//! keeps the Mac's pointer frozen and hidden while [`Machine::grabbed`]. The sender
//! takes what's for the device from [`Machine::take`], and the listener gives
//! [`Machine::heard`] the answers.
//!
//! The Mac must never be left without its input, so everything that can go wrong ends
//! in [`Machine::give_back`]: control ended there, the connection lost, silence, macOS
//! turning the tap off, the keyboard kept by another app, the shortcut. Silence is
//! looked for on every event as well as by the clock, so moving the mouse is enough to
//! notice, whatever other threads are stuck on.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use computer_link::{Reply, Request};
use protocol::scene::{ControlEvent, ControlState, InputButton, InputMods, MAX_CONTROL_EVENTS};
use serde::{Deserialize, Serialize};

/// How far the pointer is pushed against an edge before it goes past, in points, so
/// that just touching the edge does nothing.
pub const PUSH: f32 = 12.0;
/// How long the device may say nothing before the Mac takes its input back. It answers
/// a ping every second, so this is one lost and some to spare.
pub const QUIET: Duration = Duration::from_millis(2500);
/// How far inside the edge the pointer is put when it comes back.
const INSET: f64 = 2.0;
/// The Escape key's code.
pub const ESCAPE: u16 = 0x35;

/// How wide the strip along the edge that leads out is.
pub const STRIP: f64 = 4.0;

/// The strips that mark the edge that leads to the device.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Strips {
    pub at: Vec<Rect>,
    /// The pointer is on the device.
    pub away: bool,
}

/// The edge of the Mac's screen that leads to the device.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edge {
    Left,
    #[default]
    Right,
    Top,
    Bottom,
}

/// A display, in the Mac's global points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    fn holds(&self, (x, y): (f64, f64)) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

impl Edge {
    /// How much of a movement is towards this edge and past it.
    fn outward(self, dx: f32, dy: f32) -> f32 {
        match self {
            Edge::Left => -dx,
            Edge::Right => dx,
            Edge::Top => -dy,
            Edge::Bottom => dy,
        }
    }

    /// The display whose edge the pointer is against at `at`, and how far along it, 0 to
    /// 1. None where another display carries on past it.
    fn touched(self, displays: &[Rect], at: (f64, f64)) -> Option<(Rect, f64)> {
        let d = displays.iter().find(|d| d.holds(at))?;
        let (gap, past, along) = match self {
            Edge::Left => (at.0 - d.x, (d.x - 1.0, at.1), (at.1 - d.y) / d.h),
            Edge::Right => (d.x + d.w - 1.0 - at.0, (d.x + d.w + 1.0, at.1), (at.1 - d.y) / d.h),
            Edge::Top => (at.1 - d.y, (at.0, d.y - 1.0), (at.0 - d.x) / d.w),
            Edge::Bottom => (d.y + d.h - 1.0 - at.1, (at.0, d.y + d.h + 1.0), (at.0 - d.x) / d.w),
        };
        (gap < 1.0 && !displays.iter().any(|d| d.holds(past))).then_some((*d, along))
    }

    /// The stretches of this edge that lead out: all but those with another display past
    /// them, each [`STRIP`] wide.
    fn ways_out(self, displays: &[Rect]) -> Vec<Rect> {
        let sideways = matches!(self, Edge::Left | Edge::Right);
        // Along the edge, from and to.
        let span = |d: &Rect| if sideways { (d.y, d.y + d.h) } else { (d.x, d.x + d.w) };
        let mut out = Vec::new();
        for d in displays {
            let past = |o: &Rect| match self {
                Edge::Left => o.x < d.x && o.x + o.w >= d.x,
                Edge::Right => o.x <= d.x + d.w && o.x + o.w > d.x + d.w,
                Edge::Top => o.y < d.y && o.y + o.h >= d.y,
                Edge::Bottom => o.y <= d.y + d.h && o.y + o.h > d.y + d.h,
            };
            let mut taken: Vec<_> = displays.iter().filter(|o| past(o)).map(span).collect();
            taken.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (mut from, end) = span(d);
            let mut add = |from: f64, to: f64| {
                if to - from < 1.0 {
                    return;
                }
                let (x, y, long) = (d.x, d.y, to - from);
                out.push(match self {
                    Edge::Left => Rect { x, y: from, w: STRIP, h: long },
                    Edge::Right => Rect { x: x + d.w - STRIP, y: from, w: STRIP, h: long },
                    Edge::Top => Rect { x: from, y, w: long, h: STRIP },
                    Edge::Bottom => Rect { x: from, y: y + d.h - STRIP, w: long, h: STRIP },
                });
            };
            for (a, b) in taken {
                add(from, a.min(end));
                from = from.max(b);
            }
            add(from, end);
        }
        out
    }

    /// The point just inside this edge of `d`, `along` it.
    fn inside(self, d: Rect, along: f64) -> (f64, f64) {
        let x = d.x + (along * d.w).clamp(INSET, (d.w - INSET).max(INSET));
        let y = d.y + (along * d.h).clamp(INSET, (d.h - INSET).max(INSET));
        match self {
            Edge::Left => (d.x + INSET, y),
            Edge::Right => (d.x + d.w - 1.0 - INSET, y),
            Edge::Top => (x, d.y + INSET),
            Edge::Bottom => (x, d.y + d.h - 1.0 - INSET),
        }
    }

    /// Where the pointer comes in on a device `w` by `h`: the opposite edge.
    fn entry(self, along: f64, w: f32, h: f32) -> (f32, f32) {
        let along = along as f32;
        match self {
            Edge::Left => (w - 1.0, along * h),
            Edge::Right => (0.0, along * h),
            Edge::Top => (along * w, h - 1.0),
            Edge::Bottom => (along * w, 0.0),
        }
    }

    /// Whether `(x, y)` on the device is against the edge that leads back.
    fn leads_back(self, (x, y): (f32, f32), s: &ControlState) -> bool {
        match self {
            Edge::Left => x >= s.w - 1.5,
            Edge::Right => x <= 0.5,
            Edge::Top => y >= s.h - 1.5,
            Edge::Bottom => y <= 0.5,
        }
    }

    fn along(self, (x, y): (f32, f32), s: &ControlState) -> f64 {
        let share = match self {
            Edge::Left | Edge::Right => y / s.h.max(1.0),
            Edge::Top | Edge::Bottom => x / s.w.max(1.0),
        };
        f64::from(share)
    }
}

/// Something the mouse or keyboard did.
#[derive(Debug, Clone, PartialEq)]
pub enum Happened {
    /// The pointer is at `at`, in global points, having been moved by `dx, dy`. While
    /// it's frozen only the movement counts.
    Motion {
        at: (f64, f64),
        dx: f32,
        dy: f32,
    },
    /// `None` for a button the device has no use for.
    Button {
        button: Option<InputButton>,
        pressed: bool,
    },
    /// As the device means it: positive `dy` moves content up.
    Scroll {
        dx: f32,
        dy: f32,
    },
    Key {
        code: u16,
        pressed: bool,
        repeat: bool,
        mods: InputMods,
    },
    /// The modifiers held are these now.
    Mods(InputMods),
}

/// What becomes of an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// It's the Mac's.
    Pass,
    /// The Mac doesn't see it.
    Swallow,
}

/// What the keys type, as the device's names for them.
pub trait Layout {
    /// What key `code` types: none for one the device doesn't know, or an accent waiting
    /// for its letter.
    fn names(&mut self, code: u16, mods: InputMods) -> Vec<String>;
    /// Forget an accent that's waiting.
    fn forget(&mut self);
}

#[derive(Debug, Clone, PartialEq)]
enum Mode {
    /// No device.
    Apart,
    /// Connected, and asked for control only to learn whether it's allowed.
    Checking,
    /// The user must allow this Mac on the device.
    Waiting,
    /// At the edge, control will be asked for.
    Ready,
    /// Asked for control, with the pointer at the edge.
    Asking {
        since: Instant,
    },
    InControl,
}

/// The mode, for the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    Apart,
    Checking,
    Waiting,
    Ready,
    InControl,
}

pub struct Machine {
    edge: Edge,
    displays: Vec<Rect>,
    mode: Mode,
    /// Where the pointer left the Mac: the display, and how far along its edge.
    left: Option<(Rect, f64)>,
    /// How far it's been pushed against an edge: the Mac's, or the device's.
    push: f32,
    /// What the device last said.
    state: ControlState,
    /// Inputs sent and not answered yet, the oldest first.
    flying: VecDeque<Vec<ControlEvent>>,
    outbox: VecDeque<Request>,
    heard: Instant,
    /// The modifiers held.
    mods: InputMods,
    /// Keys held on the device, and what each was sent as: what comes up is what went
    /// down, though Shift changed in between.
    keys: HashMap<u16, Vec<String>>,
    /// Buttons held on the device.
    buttons: Vec<InputButton>,
    /// Buttons held on the Mac: a drag there doesn't leave it.
    dragging: Vec<Option<InputButton>>,
    /// Keys still held after the pointer came back. Their repeats aren't for the Mac.
    stale: HashSet<u16>,
    /// Another app keeps the keyboard to itself, as password fields do. Its keys can't be
    /// seen, so they'd go to the Mac while the user looks at the device.
    kept: bool,
    /// Why the pointer last came back, if it wasn't the user's doing.
    why: Option<String>,
}

impl Machine {
    pub fn new(now: Instant) -> Machine {
        Machine {
            edge: Edge::default(),
            displays: Vec::new(),
            mode: Mode::Apart,
            left: None,
            push: 0.0,
            state: ControlState { control: 0, x: 0.0, y: 0.0, w: 1.0, h: 1.0, prompt: false },
            flying: VecDeque::new(),
            outbox: VecDeque::new(),
            heard: now,
            mods: InputMods::default(),
            keys: HashMap::new(),
            buttons: Vec::new(),
            dragging: Vec::new(),
            stale: HashSet::new(),
            kept: false,
            why: None,
        }
    }

    pub fn standing(&self) -> Standing {
        match self.mode {
            Mode::Apart => Standing::Apart,
            Mode::Checking => Standing::Checking,
            Mode::Waiting => Standing::Waiting,
            Mode::Ready | Mode::Asking { .. } => Standing::Ready,
            Mode::InControl => Standing::InControl,
        }
    }

    /// Why the pointer came back, or couldn't leave.
    pub fn why(&self) -> Option<&str> {
        match self.kept {
            true => Some(KEPT),
            false => self.why.as_deref(),
        }
    }

    /// Whether the Mac's pointer is to be frozen and hidden.
    pub fn grabbed(&self) -> bool {
        self.mode == Mode::InControl
    }

    /// What to mark on the Mac's screen: the edge that leads to the device, once it does.
    pub fn strips(&self) -> Strips {
        match self.mode {
            Mode::Apart | Mode::Checking | Mode::Waiting => Strips::default(),
            Mode::Ready | Mode::Asking { .. } | Mode::InControl => {
                Strips { at: self.edge.ways_out(&self.displays), away: self.grabbed() }
            }
        }
    }

    /// Whether something is about to change, so the clock should be looked at often.
    pub fn busy(&self) -> bool {
        matches!(self.mode, Mode::InControl | Mode::Asking { .. })
    }

    /// Where the Mac's pointer goes once it's let go.
    pub fn place(&self) -> Option<(f64, f64)> {
        self.left.map(|(d, along)| self.edge.inside(d, along))
    }

    pub fn set_edge(&mut self, edge: Edge) {
        if edge != self.edge {
            self.give_back(None);
            (self.edge, self.push) = (edge, 0.0);
        }
    }

    /// The displays there are now.
    pub fn set_displays(&mut self, displays: Vec<Rect>) {
        self.displays = displays;
    }

    /// Whether another app keeps the keyboard to itself.
    pub fn set_kept(&mut self, kept: bool) {
        self.kept = kept;
        if kept {
            self.give_back(None);
        }
    }

    /// The device answered: see whether it allows this Mac.
    pub fn connected(&mut self, now: Instant) {
        self.apart(None);
        self.heard = now;
        self.mode = Mode::Checking;
        self.outbox.push_back(Request::Start);
    }

    /// The device is gone.
    pub fn apart(&mut self, why: Option<String>) {
        self.give_back(why);
        self.mode = Mode::Apart;
        self.outbox.clear();
        self.flying.clear();
    }

    /// The Mac has its input again. `why` is for the user, unless it was their doing.
    pub fn give_back(&mut self, why: Option<String>) {
        if !self.busy() {
            return;
        }
        // The device lets go of what's held when control ends, and needn't be told the rest.
        self.outbox.clear();
        self.outbox.push_back(Request::Stop);
        self.stale.extend(self.keys.drain().map(|(code, _)| code));
        self.buttons.clear();
        self.push = 0.0;
        self.mode = Mode::Ready;
        self.why = why;
    }

    pub fn heard(&mut self, reply: Reply, now: Instant) {
        self.heard = now;
        match reply {
            Reply::Pong => {}
            Reply::Waiting => {
                if self.busy() {
                    self.give_back(None);
                    // It has nothing to stop: this Mac isn't allowed yet.
                    self.outbox.clear();
                    self.mode = Mode::Waiting;
                } else if self.mode == Mode::Checking {
                    self.mode = Mode::Waiting;
                }
            }
            Reply::Started { state } => {
                // Inputs sent before this have been answered, or never will be.
                self.flying.clear();
                self.state = state;
                match self.mode {
                    Mode::Asking { .. } => self.enter(),
                    // It's allowed, which is all it wanted to know; or it changed its mind.
                    Mode::Checking | Mode::Waiting | Mode::Ready => {
                        self.outbox.push_back(Request::Stop);
                        self.mode = Mode::Ready;
                        self.why = None;
                    }
                    Mode::InControl | Mode::Apart => {}
                }
            }
            Reply::State { state } => {
                self.flying.pop_front();
                self.state = state;
            }
            Reply::Ended { reason } => match self.mode {
                Mode::InControl | Mode::Asking { .. } => {
                    self.give_back(Some(reason));
                    // It needn't be told.
                    self.outbox.clear();
                }
                Mode::Checking | Mode::Waiting => (self.mode, self.why) = (Mode::Ready, Some(reason)),
                Mode::Ready | Mode::Apart => {}
            },
        }
    }

    /// Look at the clock.
    pub fn tick(&mut self, now: Instant) {
        if self.busy() && now.saturating_duration_since(self.heard) > QUIET {
            self.give_back(Some("The device stopped answering.".into()));
        }
        if let Mode::Asking { since } = self.mode
            && now.saturating_duration_since(since) > QUIET
        {
            self.give_back(Some("The device didn't give control.".into()));
        }
    }

    /// macOS turned the tap off, so events went by unseen.
    pub fn tap_lost(&mut self) {
        self.give_back(Some("macOS paused sharing for a moment.".into()));
        self.dragging.clear();
        self.stale.clear();
    }

    pub fn happened(&mut self, what: &Happened, layout: &mut dyn Layout, now: Instant) -> Verdict {
        self.tick(now);
        if let Happened::Mods(mods) | Happened::Key { mods, .. } = what {
            self.mods = *mods;
        }
        if let Happened::Key { code: ESCAPE, pressed: true, mods, .. } = what
            && (mods.ctrl, mods.alt, mods.logo) == (true, true, true)
        {
            self.give_back(None);
            return Verdict::Pass;
        }
        if self.grabbed() {
            return self.lend(what, layout);
        }
        // An accent begun on one screen doesn't land on the other.
        layout.forget();
        self.watch(what, now);
        match what {
            Happened::Key { code, pressed: true, repeat: true, .. } if self.stale.contains(code) => {
                return Verdict::Swallow;
            }
            Happened::Key { code, .. } => {
                self.stale.remove(code);
            }
            _ => {}
        }
        Verdict::Pass
    }

    /// The event is the Mac's: see whether the pointer is on its way out.
    fn watch(&mut self, what: &Happened, now: Instant) {
        match what {
            Happened::Button { button, pressed: true } => {
                self.dragging.push(*button);
            }
            Happened::Button { button, pressed: false } => {
                let_go(&mut self.dragging, button);
            }
            Happened::Motion { at, dx, dy } => {
                let out = self.edge.outward(*dx, *dy);
                let touched = self.edge.touched(&self.displays, *at);
                if let Mode::Asking { .. } = self.mode {
                    match touched {
                        Some(t) if out >= 0.0 => self.left = Some(t),
                        // It changed its mind.
                        _ => self.give_back(None),
                    }
                    return;
                }
                let Some(t) = touched.filter(|_| out >= 0.0) else {
                    self.push = 0.0;
                    return;
                };
                self.push += out;
                let free = self.dragging.is_empty() && !self.kept;
                if self.mode == Mode::Ready && self.push >= PUSH && free {
                    (self.push, self.left) = (0.0, Some(t));
                    self.mode = Mode::Asking { since: now };
                    self.outbox.push_back(Request::Start);
                }
            }
            _ => {}
        }
    }

    /// The device gave control: come in at its edge.
    fn enter(&mut self) {
        let Some((_, along)) = self.left else { return self.give_back(None) };
        self.mode = Mode::InControl;
        self.push = 0.0;
        self.why = None;
        let (x, y) = self.edge.entry(along, self.state.w, self.state.h);
        self.send(ControlEvent::Move { x, y });
        if self.mods != InputMods::default() {
            self.send(ControlEvent::Mods(self.mods));
        }
    }

    /// The event is the device's.
    fn lend(&mut self, what: &Happened, layout: &mut dyn Layout) -> Verdict {
        match what {
            Happened::Motion { dx, dy, .. } => {
                let from = self.position();
                let out = -self.edge.outward(*dx, *dy);
                let held = !self.buttons.is_empty();
                if out > 0.0 && !held && self.edge.leads_back(from, &self.state) {
                    self.push += out;
                    if self.push >= PUSH {
                        let along = self.edge.along(from, &self.state);
                        self.left = self.left.map(|(d, _)| (d, along));
                        self.give_back(None);
                        return Verdict::Swallow;
                    }
                } else if out < 0.0 {
                    self.push = 0.0;
                }
                self.send(ControlEvent::Motion { dx: *dx, dy: *dy });
            }
            Happened::Button { button: Some(button), pressed } => {
                if *pressed {
                    self.buttons.push(*button);
                } else if !let_go(&mut self.buttons, button) {
                    // It went down on the Mac.
                    let_go(&mut self.dragging, &Some(*button));
                    return Verdict::Pass;
                }
                self.send(ControlEvent::Button { button: *button, pressed: *pressed });
            }
            Happened::Button { button: None, pressed } => {
                if !pressed && let_go(&mut self.dragging, &None) {
                    return Verdict::Pass;
                }
            }
            Happened::Scroll { dx, dy } => self.send(ControlEvent::Scroll { dx: *dx, dy: *dy }),
            Happened::Mods(mods) => self.send(ControlEvent::Mods(*mods)),
            Happened::Key { code, pressed: true, repeat, mods } => {
                // It went down on the Mac, and the repeats are of that.
                if *repeat && !self.keys.contains_key(code) {
                    return Verdict::Swallow;
                }
                let names = match (repeat, self.keys.get(code)) {
                    (true, Some(names)) => names.clone(),
                    _ => layout.names(*code, *mods),
                };
                self.stale.remove(code);
                for key in names.iter().cloned() {
                    self.send(ControlEvent::Key { key, pressed: true });
                }
                self.keys.insert(*code, names);
            }
            Happened::Key { code, pressed: false, .. } => {
                // One that went down on the Mac must come up there.
                let Some(names) = self.keys.remove(code) else { return Verdict::Pass };
                for key in names {
                    self.send(ControlEvent::Key { key, pressed: false });
                }
            }
        }
        Verdict::Swallow
    }

    /// Put `event` in the outbox, adding movement and scrolling to what's waiting there.
    fn send(&mut self, event: ControlEvent) {
        let Some(Request::Input { events }) = self.outbox.back_mut() else {
            return self.outbox.push_back(Request::Input { events: vec![event] });
        };
        let full = events.len() >= MAX_CONTROL_EVENTS;
        match (events.last_mut(), &event) {
            (Some(ControlEvent::Motion { dx, dy }), ControlEvent::Motion { dx: x, dy: y })
            | (Some(ControlEvent::Scroll { dx, dy }), ControlEvent::Scroll { dx: x, dy: y }) => {
                *dx += x;
                *dy += y;
            }
            _ if full => {
                self.outbox.push_back(Request::Input { events: vec![event] });
            }
            _ => events.push(event),
        }
    }

    /// Whether there's something for the device.
    pub fn has_some(&self) -> bool {
        !self.outbox.is_empty()
    }

    /// The next thing to send to the device, which will be sent.
    pub fn take(&mut self) -> Option<Request> {
        let first = self.outbox.pop_front()?;
        if let Request::Input { events } = &first {
            self.flying.push_back(events.clone());
        }
        Some(first)
    }

    /// Where the pointer is on the device: where it was last said to be, moved by what
    /// it hasn't answered yet.
    fn position(&self) -> (f32, f32) {
        let waiting = self.outbox.iter().filter_map(|r| match r {
            Request::Input { events } => Some(events),
            _ => None,
        });
        let (w, h) = ((self.state.w - 1.0).max(0.0), (self.state.h - 1.0).max(0.0));
        self.flying.iter().chain(waiting).flatten().fold((self.state.x, self.state.y), |(x, y), e| match e {
            ControlEvent::Move { x, y } => (*x, *y),
            ControlEvent::Motion { dx, dy } => ((x + dx).clamp(0.0, w), (y + dy).clamp(0.0, h)),
            _ => (x, y),
        })
    }
}

/// Another app keeps the keyboard.
const KEPT: &str = "Another app is keeping the keyboard to itself, as password fields do. \
                    Sharing goes on once it lets go.";

/// Take `button` out of those `held`; false if it wasn't.
fn let_go<T: PartialEq>(held: &mut Vec<T>, button: &T) -> bool {
    let before = held.len();
    held.retain(|b| b != button);
    held.len() < before
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Types the key's code as a letter: 0 is a. Shift makes it a capital.
    #[derive(Default)]
    struct Letters;

    impl Layout for Letters {
        fn names(&mut self, code: u16, mods: InputMods) -> Vec<String> {
            let c = char::from(b'a' + code as u8);
            vec![if mods.shift { c.to_ascii_uppercase() } else { c }.to_string()]
        }
        fn forget(&mut self) {}
    }

    /// A Mac with one 1000 by 500 display, and a device of 2000 by 1000 to its right.
    struct Desk {
        m: Machine,
        now: Instant,
    }

    const MAC: Rect = Rect { x: 0.0, y: 0.0, w: 1000.0, h: 500.0 };

    fn state(x: f32, y: f32) -> ControlState {
        ControlState { control: 1, x, y, w: 2000.0, h: 1000.0, prompt: false }
    }

    impl Desk {
        fn new() -> Desk {
            let now = Instant::now();
            let mut m = Machine::new(now);
            m.set_displays(vec![MAC]);
            Desk { m, now }
        }

        /// Connected and allowed.
        fn ready() -> Desk {
            let mut d = Desk::new();
            d.m.connected(d.now);
            assert_eq!((d.m.standing(), d.sent()), (Standing::Checking, vec![Request::Start]));
            d.hear(Reply::Started { state: state(5.0, 5.0) });
            assert_eq!((d.m.standing(), d.sent()), (Standing::Ready, vec![Request::Stop]));
            d
        }

        /// In control, the pointer having left a quarter of the way down.
        fn lent() -> Desk {
            let mut d = Desk::ready();
            assert_eq!(d.push(PUSH), Verdict::Pass);
            assert_eq!(d.sent(), vec![Request::Start]);
            assert!(!d.m.grabbed(), "not before the device says so");
            d.hear(Reply::Started { state: state(900.0, 900.0) });
            assert!(d.m.grabbed());
            assert_eq!(d.events(), vec![ControlEvent::Move { x: 0.0, y: 250.0 }]);
            d.hear(Reply::State { state: state(0.0, 250.0) });
            d
        }

        fn hear(&mut self, r: Reply) {
            self.m.heard(r, self.now);
        }

        fn does(&mut self, what: Happened) -> Verdict {
            self.m.happened(&what, &mut Letters, self.now)
        }

        fn moves(&mut self, dx: f32, dy: f32) -> Verdict {
            self.does(Happened::Motion { at: (500.0, 125.0), dx, dy })
        }

        /// Push against the Mac's right edge.
        fn push(&mut self, dx: f32) -> Verdict {
            self.does(Happened::Motion { at: (999.0, 125.0), dx, dy: 0.0 })
        }

        fn key(&mut self, code: u16, pressed: bool, repeat: bool, mods: InputMods) -> Verdict {
            self.does(Happened::Key { code, pressed, repeat, mods })
        }

        fn button(&mut self, pressed: bool) -> Verdict {
            self.does(Happened::Button { button: Some(InputButton::Primary), pressed })
        }

        fn sent(&mut self) -> Vec<Request> {
            std::iter::from_fn(|| self.m.take()).collect()
        }

        fn events(&mut self) -> Vec<ControlEvent> {
            let inputs = self.sent().into_iter().map(|r| match r {
                Request::Input { events } => events,
                r => panic!("{r:?}"),
            });
            inputs.flatten().collect()
        }

        /// The Mac has its input: it was told to stop, and everything is the Mac's.
        fn is_back(&mut self) {
            assert!(!self.m.grabbed());
            assert_eq!(self.moves(1.0, 0.0), Verdict::Pass);
            assert_eq!(self.button(true), Verdict::Pass);
            assert_eq!(self.button(false), Verdict::Pass);
            assert_eq!(self.key(1, true, false, NONE), Verdict::Pass);
            assert_eq!(self.key(1, false, false, NONE), Verdict::Pass);
            assert_eq!(self.does(Happened::Scroll { dx: 0.0, dy: 1.0 }), Verdict::Pass);
        }
    }

    const NONE: InputMods = InputMods { ctrl: false, alt: false, shift: false, logo: false };
    const SHIFT: InputMods = InputMods { shift: true, ..NONE };
    const WAY_OUT: InputMods = InputMods { ctrl: true, alt: true, logo: true, ..NONE };

    fn key(key: &str, pressed: bool) -> ControlEvent {
        ControlEvent::Key { key: key.into(), pressed }
    }

    #[test]
    fn it_waits_to_be_allowed() {
        let mut d = Desk::new();
        d.m.connected(d.now);
        d.hear(Reply::Waiting);
        assert_eq!(d.m.standing(), Standing::Waiting);
        d.sent();
        d.push(100.0);
        assert_eq!(d.sent(), vec![], "it isn't allowed yet");
        d.hear(Reply::Started { state: state(0.0, 0.0) });
        assert_eq!((d.m.standing(), d.sent()), (Standing::Ready, vec![Request::Stop]));
        assert!(!d.m.grabbed(), "being allowed takes nothing over");
    }

    #[test]
    fn it_leaves_only_when_pushed_past_the_edge() {
        let mut d = Desk::ready();
        d.push(PUSH - 1.0);
        d.moves(-1.0, 0.0);
        d.push(PUSH - 1.0);
        assert_eq!(d.sent(), vec![]);
        d.push(1.0);
        assert_eq!(d.sent(), vec![Request::Start]);
        // It turns back before the device answers.
        d.moves(-5.0, 0.0);
        assert_eq!(d.sent(), vec![Request::Stop]);
        d.hear(Reply::Started { state: state(0.0, 0.0) });
        assert!(!d.m.grabbed());
        assert_eq!(d.sent(), vec![Request::Stop]);
    }

    #[test]
    fn it_doesnt_leave_in_the_middle_of_a_drag() {
        let mut d = Desk::ready();
        d.button(true);
        d.push(100.0);
        assert_eq!(d.sent(), vec![]);
        d.button(false);
        d.push(1.0);
        assert_eq!(d.sent(), vec![Request::Start]);
    }

    #[test]
    fn an_edge_with_another_display_past_it_leads_there() {
        let right = Rect { x: 1000.0, y: 0.0, w: 800.0, h: 300.0 };
        let both = [MAC, right];
        assert_eq!(Edge::Right.touched(&both, (999.5, 100.0)), None);
        assert_eq!(Edge::Right.touched(&both, (999.5, 400.0)), Some((MAC, 0.8)), "below the other");
        assert_eq!(Edge::Right.touched(&both, (1799.0, 150.0)), Some((right, 0.5)));
        assert_eq!(Edge::Left.touched(&both, (0.0, 0.0)), Some((MAC, 0.0)));
        assert_eq!(Edge::Left.touched(&both, (1000.0, 5.0)), None);
        assert_eq!(Edge::Top.touched(&both, (500.0, 0.5)), Some((MAC, 0.5)));
        assert_eq!(Edge::Bottom.touched(&both, (500.0, 499.9)), Some((MAC, 0.5)));
        assert_eq!(Edge::Bottom.touched(&both, (500.0, 497.0)), None);
    }

    #[test]
    fn the_strip_is_where_the_pointer_can_leave() {
        let right = Rect { x: 1000.0, y: 100.0, w: 800.0, h: 300.0 };
        let both = [MAC, right];
        let r = |x, y, w, h| Rect { x, y, w, h };
        for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
            let ways = edge.ways_out(&both);
            // The two say the same, all along both displays.
            for d in both {
                for i in 0..100 {
                    let at = edge.inside(d, f64::from(i) / 100.0);
                    let at = match edge {
                        Edge::Left => (d.x, at.1),
                        Edge::Right => (d.x + d.w - 0.5, at.1),
                        Edge::Top => (at.0, d.y),
                        Edge::Bottom => (at.0, d.y + d.h - 0.5),
                    };
                    let marked = ways.iter().any(|w| w.holds(at));
                    assert_eq!(marked, edge.touched(&both, at).is_some(), "{edge:?} {at:?}");
                }
            }
        }
        assert_eq!(
            Edge::Right.ways_out(&both),
            [r(996.0, 0.0, STRIP, 100.0), r(996.0, 400.0, STRIP, 100.0), r(1796.0, 100.0, STRIP, 300.0)]
        );
    }

    #[test]
    fn the_strip_shows_once_theres_somewhere_to_go() {
        let mut d = Desk::new();
        assert_eq!(d.m.strips(), Strips::default());
        d.m.connected(d.now);
        d.hear(Reply::Waiting);
        assert_eq!(d.m.strips(), Strips::default(), "it isn't allowed yet");
        d.hear(Reply::Started { state: state(0.0, 0.0) });
        let at = vec![Rect { x: 996.0, y: 0.0, w: STRIP, h: 500.0 }];
        assert_eq!(d.m.strips(), Strips { at: at.clone(), away: false });
        assert_eq!(Desk::lent().m.strips(), Strips { at, away: true });
        d.m.apart(None);
        assert_eq!(d.m.strips(), Strips::default());
    }

    #[test]
    fn each_edge_comes_in_at_the_opposite_one() {
        for (edge, entry) in [
            (Edge::Left, (1999.0, 500.0)),
            (Edge::Right, (0.0, 500.0)),
            (Edge::Top, (1000.0, 999.0)),
            (Edge::Bottom, (1000.0, 0.0)),
        ] {
            assert_eq!(edge.entry(0.5, 2000.0, 1000.0), entry);
            assert!(edge.leads_back(entry, &state(0.0, 0.0)), "{edge:?}");
            assert!(MAC.holds(edge.inside(MAC, 0.0)) && MAC.holds(edge.inside(MAC, 1.0)));
            assert_eq!(edge.touched(&[MAC], edge.inside(MAC, 0.5)), None, "clear of the edge");
        }
    }

    #[test]
    fn in_control_the_mac_sees_nothing_and_the_device_everything() {
        let mut d = Desk::lent();
        for what in [
            Happened::Motion { at: (999.0, 125.0), dx: 3.0, dy: 4.0 },
            Happened::Motion { at: (999.0, 125.0), dx: 2.0, dy: 1.0 },
            Happened::Button { button: Some(InputButton::Secondary), pressed: true },
            Happened::Button { button: Some(InputButton::Secondary), pressed: false },
            Happened::Button { button: None, pressed: true },
            Happened::Scroll { dx: 0.0, dy: 5.0 },
            Happened::Scroll { dx: 1.0, dy: 5.0 },
            Happened::Mods(SHIFT),
        ] {
            assert_eq!(d.does(what), Verdict::Swallow);
        }
        let press = |pressed| ControlEvent::Button { button: InputButton::Secondary, pressed };
        assert_eq!(
            d.events(),
            vec![
                ControlEvent::Motion { dx: 5.0, dy: 5.0 },
                press(true),
                press(false),
                ControlEvent::Scroll { dx: 1.0, dy: 10.0 },
                ControlEvent::Mods(SHIFT),
            ]
        );
    }

    #[test]
    fn a_key_comes_up_as_it_went_down() {
        let mut d = Desk::lent();
        d.key(0, true, false, SHIFT);
        d.key(0, true, true, NONE);
        assert_eq!(d.key(0, false, false, NONE), Verdict::Swallow);
        assert_eq!(d.events(), vec![key("A", true), key("A", true), key("A", false)]);
    }

    #[test]
    fn what_went_down_on_the_mac_comes_up_there() {
        let mut d = Desk::ready();
        d.key(3, true, false, NONE);
        d.push(PUSH);
        d.hear(Reply::Started { state: state(0.0, 0.0) });
        d.sent();
        assert_eq!(d.key(3, true, true, NONE), Verdict::Swallow, "its repeats are nobody's");
        assert_eq!(d.key(3, false, false, NONE), Verdict::Pass);
        assert_eq!(d.button(false), Verdict::Pass);
        assert_eq!(d.sent(), vec![]);
    }

    #[test]
    fn a_key_held_as_it_comes_back_doesnt_type_on_the_mac() {
        let mut d = Desk::lent();
        d.key(2, true, false, NONE);
        d.sent();
        d.hear(Reply::Ended { reason: "Ended there".into() });
        assert_eq!(d.key(2, true, true, NONE), Verdict::Swallow);
        assert_eq!(d.key(2, false, false, NONE), Verdict::Pass);
        assert_eq!(d.key(2, true, false, NONE), Verdict::Pass);
        assert_eq!(d.key(2, true, true, NONE), Verdict::Pass);
    }

    #[test]
    fn no_longer_allowed_it_lets_go_of_whats_held() {
        let mut d = Desk::lent();
        d.key(2, true, false, NONE);
        d.sent();
        d.hear(Reply::Waiting);
        assert_eq!((d.m.standing(), d.m.grabbed(), d.sent()), (Standing::Waiting, false, vec![]));
        assert!(d.m.keys.is_empty());
        assert_eq!(d.key(2, true, true, NONE), Verdict::Swallow);
    }

    #[test]
    fn pushed_past_the_devices_edge_it_comes_back() {
        let mut d = Desk::lent();
        // Off to the right, down, and back: none of it answered yet.
        d.moves(300.0, 500.0);
        d.sent();
        d.moves(-299.0, 0.0);
        d.moves(-50.0, 0.0);
        assert!(d.m.grabbed(), "that only got it to the edge");
        d.moves(-PUSH + 1.0, 0.0);
        assert!(d.m.grabbed());
        d.moves(-1.0, 0.0);
        assert!(!d.m.grabbed());
        assert_eq!(d.sent(), vec![Request::Stop]);
        // Three quarters of the way down there is that here.
        assert_eq!(d.m.place(), Some((997.0, 375.0)));
        assert_eq!(d.m.why(), None);
        d.is_back();
    }

    #[test]
    fn it_goes_by_where_the_device_says_the_pointer_is() {
        let mut d = Desk::lent();
        d.moves(100.0, 0.0);
        d.sent();
        // Something there kept it at the edge.
        d.hear(Reply::State { state: state(0.0, 250.0) });
        d.moves(-PUSH, 0.0);
        assert!(!d.m.grabbed());
    }

    #[test]
    fn a_drag_on_the_device_stays_there() {
        let mut d = Desk::lent();
        d.button(true);
        d.moves(-500.0, 0.0);
        assert!(d.m.grabbed());
        d.button(false);
        d.moves(-PUSH, 0.0);
        assert!(!d.m.grabbed());
    }

    #[test]
    fn the_shortcut_is_the_macs_alone_and_ends_it() {
        let mut d = Desk::lent();
        d.does(Happened::Mods(WAY_OUT));
        d.sent();
        assert_eq!(d.key(ESCAPE, true, false, WAY_OUT), Verdict::Pass);
        assert_eq!(d.sent(), vec![Request::Stop], "it isn't sent");
        assert_eq!(d.key(ESCAPE, false, false, WAY_OUT), Verdict::Pass);
        d.is_back();
        // It works however little is going on.
        assert_eq!(Desk::ready().key(ESCAPE, true, false, WAY_OUT), Verdict::Pass);
        // Escape alone is a key.
        assert_eq!(Desk::lent().key(ESCAPE, true, false, NONE), Verdict::Swallow);
    }

    #[test]
    fn whatever_goes_wrong_it_comes_back() {
        type Wrong = fn(&mut Desk);
        let all: [(&str, Wrong, Option<&str>); 6] = [
            ("ended", |d| d.hear(Reply::Ended { reason: "Ended there".into() }), Some("Ended there")),
            ("not allowed", |d| d.hear(Reply::Waiting), None),
            ("lost", |d| d.m.apart(Some("gone".into())), Some("gone")),
            ("tap", |d| d.m.tap_lost(), Some("macOS paused sharing for a moment.")),
            ("keyboard kept", |d| d.m.set_kept(true), Some(KEPT)),
            ("edge", |d| d.m.set_edge(Edge::Left), None),
        ];
        for (name, wrong, why) in all {
            let mut d = Desk::lent();
            d.key(0, true, false, NONE);
            d.button(true);
            wrong(&mut d);
            assert!(!d.m.grabbed(), "{name}");
            assert_eq!(d.m.why(), why, "{name}");
            assert!(d.m.place().is_some_and(|p| MAC.holds(p)), "{name}");
            d.button(false);
            d.is_back();
        }
    }

    #[test]
    fn silence_is_noticed_by_the_next_event_or_the_clock() {
        for by_clock in [true, false] {
            let mut d = Desk::lent();
            d.now += QUIET;
            assert_eq!(d.moves(1.0, 0.0), Verdict::Swallow);
            d.hear(Reply::Pong);
            d.now += QUIET;
            assert_eq!(d.moves(1.0, 0.0), Verdict::Swallow, "a pong will do");
            d.now += Duration::from_millis(1);
            if by_clock {
                d.m.tick(d.now);
                assert!(!d.m.grabbed());
            }
            assert_eq!(d.moves(1.0, 0.0), Verdict::Pass);
            assert_eq!(d.m.why(), Some("The device stopped answering."));
            d.is_back();
        }
    }

    #[test]
    fn a_device_that_never_gives_control_isnt_waited_for() {
        let mut d = Desk::ready();
        d.push(PUSH);
        assert_eq!(d.sent(), vec![Request::Start]);
        d.now += Duration::from_secs(1);
        d.hear(Reply::Pong);
        d.now += QUIET;
        d.hear(Reply::Pong);
        d.m.tick(d.now);
        assert_eq!(d.sent(), vec![Request::Stop]);
        d.is_back();
    }

    #[test]
    fn it_stays_while_another_app_keeps_the_keyboard() {
        let mut d = Desk::ready();
        d.m.set_kept(true);
        d.push(100.0);
        assert_eq!((d.sent(), d.m.why()), (vec![], Some(KEPT)));
        d.m.set_kept(false);
        d.push(1.0);
        assert_eq!((d.sent(), d.m.why()), (vec![Request::Start], None));
    }

    #[test]
    fn a_burst_goes_in_requests_the_device_takes() {
        let mut d = Desk::lent();
        for _ in 0..MAX_CONTROL_EVENTS {
            d.key(0, true, false, NONE);
            d.key(0, false, false, NONE);
        }
        let sizes: Vec<usize> = d
            .sent()
            .iter()
            .map(|r| match r {
                Request::Input { events } => events.len(),
                r => panic!("{r:?}"),
            })
            .collect();
        assert_eq!(sizes, [MAX_CONTROL_EVENTS; 2]);
    }
}
