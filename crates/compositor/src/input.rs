//! Input that both backends share: one pointer and one keyboard (a seat), and what
//! they do to the scene through the window manager.
//!
//! Backends translate their own events (winit, or libinput on the device) into
//! [`Input`], so dragging, raising and shortcuts behave the same everywhere and
//! are tested here without a device.

use protocol::NodeId;
use protocol::keymap::{Chord, ChordKey, Held, ModKey, ModKeys};

use crate::scene::Scene;
use crate::wm::WindowManager;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Input {
    /// Relative pointer motion from a mouse or touchpad, in pixels.
    Motion { dx: f32, dy: f32 },
    /// Absolute pointer position from a tablet or a hosted window, in pixels.
    MotionTo { x: f32, y: f32 },
    /// The primary (left) button.
    Button { pressed: bool },
    /// The secondary (right) button, or a two-finger click on a touchpad, or
    /// Control-click on a Mac: it opens a node's context menu.
    Secondary { pressed: bool },
    /// A key press (or a repeat).
    Key { key: Key, mods: Mods },
    /// A key let go: the same `key` its press was, whatever modifiers changed
    /// meanwhile (see [`KeysDown`]).
    KeyUp { key: Key },
    /// Every key counts as let go: the keyboard went somewhere else (another
    /// window of the system the desktop is a window of).
    KeysUp,
    /// Scrolling, in pixels: positive `dy` moves content up (a wheel turned
    /// toward you), as on every desktop.
    Scroll { dx: f32, dy: f32 },
    /// A two-finger pinch on a touchpad, as the factor it grew by since the last
    /// one (above 1 spreading apart, below 1 pinching in). It zooms a canvas
    /// about the pointer.
    Pinch { scale: f32 },
    /// The modifier keys held changed (sent before a click they change, so a
    /// Shift-click or Command-click can see them).
    Modifiers(Mods),
    /// The keys that follow are typed on this device (its number in
    /// [`crate::desktop::Connected`]). Sent as it changes.
    Keyboard { device: u32 },
    /// A macro pad's button was pressed: the kernel's code for it. It types nothing.
    PadButton { device: u32, code: u32 },
    /// A media key (play/pause, next, volume). The compositor sends it to audiod;
    /// no app sees it.
    Media(MediaKey),
}

/// The keys a keyboard has for music, wherever the focus is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKey {
    /// Play/Pause (most keyboards' one play key), or a separate Play key.
    PlayPause,
    Pause,
    Stop,
    Next,
    Previous,
    VolumeUp,
    VolumeDown,
    BrightnessUp,
    BrightnessDown,
    Mute,
}

/// What a keyboard or pad is called each time it's plugged in: its USB vendor and
/// product, then its serial number (`uniq`, as the kernel says it) or else the port
/// it's in (from `phys`: `usb-0000:01:00.0-1.2/input0`). Its parts, such as a
/// keyboard's volume knob, are one device.
pub fn device_id(vendor: u32, product: u32, uniq: &str, phys: &str) -> String {
    let kind = format!("{vendor:04x}:{product:04x}");
    let port = phys.trim().split('/').next().unwrap_or_default();
    match (uniq.trim(), port) {
        ("", "") => kind,
        ("", port) => format!("{kind}@{port}"),
        // The setting's key has a slash of its own.
        (serial, _) => format!("{kind}:{}", serial.replace('/', "-")),
    }
}

/// The scroll wheel's speeds to choose from (`input.scroll_speed`), as multiples
/// of its usual step: the least and the most it may be.
pub const SCROLL_SPEEDS: (f32, f32) = (0.25, 4.0);

/// The scroll speed an `input.scroll_speed` setting's value asks for: within
/// [`SCROLL_SPEEDS`], and 1 without a number.
pub fn scroll_speed(value: Option<&serde_json::Value>) -> f32 {
    match value.and_then(serde_json::Value::as_f64) {
        Some(v) if v.is_finite() => (v as f32).clamp(SCROLL_SPEEDS.0, SCROLL_SPEEDS.1),
        _ => 1.0,
    }
}

/// The least and the most the pointer's speed may be (`input.pointer_speed`), as
/// libinput counts it: 0 is a device's usual speed.
pub const POINTER_SPEEDS: (f64, f64) = (-1.0, 1.0);

/// How the pointer's speed follows the mouse's (`input.pointer_acceleration`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerAcceleration {
    /// Moving the mouse faster moves the pointer further.
    Adaptive,
    /// The pointer goes as far as the mouse does, however fast it's moved.
    Flat,
}

/// What the user set for how a mouse moves the pointer. `None` is what each
/// device does by itself.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PointerMotion {
    /// Within [`POINTER_SPEEDS`].
    pub speed: Option<f64>,
    pub acceleration: Option<PointerAcceleration>,
}

impl PointerMotion {
    /// What the `input.pointer_speed` and `input.pointer_acceleration` settings'
    /// values ask for: a number, kept within [`POINTER_SPEEDS`], and `"adaptive"`
    /// or `"flat"`. Anything else leaves that to the device.
    pub fn from_settings(
        speed: Option<&serde_json::Value>,
        acceleration: Option<&serde_json::Value>,
    ) -> PointerMotion {
        PointerMotion {
            speed: speed
                .and_then(serde_json::Value::as_f64)
                .filter(|v| v.is_finite())
                .map(|v| v.clamp(POINTER_SPEEDS.0, POINTER_SPEEDS.1)),
            acceleration: match acceleration.and_then(serde_json::Value::as_str) {
                Some("adaptive") => Some(PointerAcceleration::Adaptive),
                Some("flat") => Some(PointerAcceleration::Flat),
                _ => None,
            },
        }
    }
}

/// The media key for an XKB keysym (the `XF86Audio…` ones, and the screen's brightness), if it is one.
pub fn media_from_keysym(keysym: u32) -> Option<MediaKey> {
    Some(match keysym {
        0x1008_ff14 => MediaKey::PlayPause, // XF86AudioPlay: what KEY_PLAYPAUSE gives
        0x1008_ff31 => MediaKey::Pause,     // XF86AudioPause
        0x1008_ff15 => MediaKey::Stop,      // XF86AudioStop
        0x1008_ff17 => MediaKey::Next,      // XF86AudioNext
        0x1008_ff16 => MediaKey::Previous,  // XF86AudioPrev
        0x1008_ff13 => MediaKey::VolumeUp,  // XF86AudioRaiseVolume
        0x1008_ff11 => MediaKey::VolumeDown, // XF86AudioLowerVolume
        0x1008_ff12 => MediaKey::Mute,      // XF86AudioMute
        0x1008_ff02 => MediaKey::BrightnessUp, // XF86MonBrightnessUp
        0x1008_ff03 => MediaKey::BrightnessDown, // XF86MonBrightnessDown
        _ => return None,
    })
}

/// A key, as text editing and shortcuts need it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Tab,
    Enter,
    Escape,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    /// A key that types this character, with Shift applied (`A`, `!`, ` `).
    Char(char),
}

/// The keys down, by the backend's code for each, and what each was as it was
/// pressed: let go, it's that key again, though Shift came up first.
#[derive(Debug)]
pub struct KeysDown<C>(Vec<(C, Key)>);

impl<C> Default for KeysDown<C> {
    fn default() -> Self {
        KeysDown(Vec::new())
    }
}

impl<C: PartialEq> KeysDown<C> {
    /// `code` was pressed (not a repeat), and is `key`. Returns what it was
    /// before, if its release was never seen: that's let go first.
    pub fn press(&mut self, code: C, key: Key) -> Option<Key> {
        let lost = self.release(&code);
        self.0.push((code, key));
        lost
    }

    /// `code` was let go: the key it was, if it was down.
    pub fn release(&mut self, code: &C) -> Option<Key> {
        let at = self.0.iter().position(|(c, _)| c == code)?;
        Some(self.0.swap_remove(at).1)
    }

    /// The key `code` is, if it's down.
    pub fn get(&self, code: &C) -> Option<Key> {
        self.0.iter().find(|(c, _)| c == code).map(|&(_, key)| key)
    }

    /// None is down any more.
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// Modifier keys held during a key press.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Super or Command.
    pub logo: bool,
}

/// What the modifier keys held mean to a widget that's typed into. Text takes a
/// Mac's and a PC's editing keys at once, whichever keys are Mod and Sys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Typing {
    /// Shift: the selection grows.
    pub extend: bool,
    /// Arrows, Backspace and Delete go by words: Option as on a Mac, Ctrl as on a PC.
    pub word: bool,
    /// They go to the line's ends (up and down, the text's): Command.
    pub line: bool,
    /// Home and End go to the whole text's ends: Command or Ctrl.
    pub whole: bool,
    /// Up and Down go by paragraphs: Option.
    pub paragraph: bool,
    /// Ctrl and a letter edits as in Emacs, and as macOS text fields do.
    pub emacs: bool,
    /// A command key is held: a letter types nothing.
    pub command: bool,
    /// One is held that isn't Ctrl: nothing a shell or a page takes.
    pub command_only: bool,
}

impl From<Mods> for Held {
    fn from(m: Mods) -> Held {
        Held { command: m.logo, ctrl: m.ctrl, alt: m.alt, shift: m.shift }
    }
}

impl Mods {
    /// The one place that says what each key does in text.
    pub fn typing(&self, keys: ModKeys) -> Typing {
        let alt_is_mod = self.alt && keys.mod_key() == ModKey::Alt;
        Typing {
            extend: self.shift,
            word: self.alt || (self.ctrl && !self.logo),
            line: self.logo,
            whole: self.ctrl || self.logo,
            paragraph: self.alt,
            emacs: self.ctrl && !self.logo && !self.alt,
            command: self.ctrl || self.logo || alt_is_mod,
            command_only: self.logo || alt_is_mod,
        }
    }

    /// The keys held to type `chord`.
    pub fn of(chord: &Chord, keys: ModKeys) -> Mods {
        Mods {
            ctrl: chord.holds(ModKey::Ctrl, keys),
            alt: chord.holds(ModKey::Alt, keys),
            shift: chord.shift,
            logo: chord.holds(ModKey::Command, keys),
        }
    }

    /// Whether `key` with these is a control character, as a terminal takes it:
    /// Ctrl alone with a letter or a bracket (Ctrl-C).
    pub fn control_character(&self, key: ChordKey) -> bool {
        self.ctrl
            && !self.logo
            && !self.alt
            && !self.shift
            && matches!(key, ChordKey::Char(c) if c.is_ascii_alphabetic() || matches!(c, '[' | ']' | '\\'))
    }
}

/// The chord `key` with `mods` held is, where `keys` are Mod and Sys.
pub fn chord(key: Key, mods: Mods, keys: ModKeys) -> Chord {
    let key = match key {
        Key::Tab => ChordKey::Tab,
        Key::Enter => ChordKey::Enter,
        Key::Escape => ChordKey::Escape,
        Key::Backspace => ChordKey::Backspace,
        Key::Delete => ChordKey::Delete,
        Key::Left => ChordKey::Left,
        Key::Right => ChordKey::Right,
        Key::Up => ChordKey::Up,
        Key::Down => ChordKey::Down,
        Key::Home => ChordKey::Home,
        Key::End => ChordKey::End,
        Key::PageUp => ChordKey::PageUp,
        Key::PageDown => ChordKey::PageDown,
        Key::Char(c) => ChordKey::Char(c),
    };
    Chord::pressed(key, mods.into(), keys)
}

/// The [`Key`] for an XKB keysym, given the character it types (`utf32`, 0 if
/// none). Used by the KMS backend; here so it's tested everywhere.
pub fn key_from_keysym(keysym: u32, utf32: u32) -> Option<Key> {
    Some(match keysym {
        0xff09 | 0xfe20 => Key::Tab, // Tab, ISO_Left_Tab (Shift+Tab)
        0xff0d | 0xff8d => Key::Enter,
        0xff1b => Key::Escape,
        0xff08 => Key::Backspace,
        0xffff => Key::Delete,
        0xff51 => Key::Left,
        0xff52 => Key::Up,
        0xff53 => Key::Right,
        0xff54 => Key::Down,
        0xff50 => Key::Home,
        0xff57 => Key::End,
        0xff55 => Key::PageUp,
        0xff56 => Key::PageDown,
        _ => match char::from_u32(utf32) {
            Some(c) if !c.is_control() => Key::Char(c),
            // With Ctrl held, xkb gives a control character (Ctrl-A is U+0001):
            // the key is still the letter, for Ctrl-A and the like.
            _ if (0x20..=0x7e).contains(&keysym) => Key::Char(char::from(keysym as u8)),
            _ => return None,
        },
    })
}

/// What one input changed, for the backend to act on.
#[derive(Debug, Default, PartialEq)]
pub struct Effect {
    /// The cursor moved, so a hardware cursor must follow it.
    pub cursor_moved: bool,
    /// A title-bar drag of this window ended.
    pub dropped: Option<NodeId>,
    /// An action raised this window.
    pub raised: Option<NodeId>,
}

/// One pointer and keyboard. The cursor stays inside the screen.
#[derive(Debug)]
pub struct Seat {
    cursor: (f32, f32),
    bounds: (f32, f32),
    mods: Mods,
}

/// The nearest point to `(x, y)` on a screen of size `bounds`.
fn clamp(bounds: (f32, f32), x: f32, y: f32) -> (f32, f32) {
    (x.clamp(0.0, (bounds.0 - 1.0).max(0.0)), y.clamp(0.0, (bounds.1 - 1.0).max(0.0)))
}

/// Where `input` takes a pointer at `at` on a screen of size `bounds`, if it moves it.
pub fn moved(at: (f32, f32), input: &Input, bounds: (f32, f32)) -> Option<(f32, f32)> {
    match *input {
        Input::Motion { dx, dy } => Some(clamp(bounds, at.0 + dx, at.1 + dy)),
        Input::MotionTo { x, y } => Some(clamp(bounds, x, y)),
        _ => None,
    }
}

impl Seat {
    /// A seat for a `w` by `h` screen, with the cursor in the middle.
    pub fn new(w: f32, h: f32) -> Seat {
        Seat { cursor: (w / 2.0, h / 2.0), bounds: (w, h), mods: Mods::default() }
    }

    pub fn cursor(&self) -> (f32, f32) {
        self.cursor
    }

    /// The modifier keys held now.
    pub fn mods(&self) -> Mods {
        self.mods
    }

    /// The screen size the cursor is kept inside.
    pub fn bounds(&self) -> (f32, f32) {
        self.bounds
    }

    /// The screen changed size; pull the cursor back inside it.
    pub fn set_bounds(&mut self, w: f32, h: f32) {
        self.bounds = (w, h);
        self.cursor = self.clamp(self.cursor.0, self.cursor.1);
    }

    /// Make each run of pointer moves in `inputs` one move to where the run ends
    /// (kept on screen at every step, as handling them one by one would), so a
    /// batch costs one hover, not one per move. A mouse reports about 125 moves a
    /// second; over a window of thousands of nodes, handling each one fell behind
    /// every frame drawn, and the cursor trailed the mouse by half a second.
    /// Everything else keeps its place and order: a click still lands where the
    /// moves before it took the pointer.
    pub fn coalesce(&self, inputs: &mut Vec<Input>) {
        let mut at = self.cursor;
        let mut out: Vec<Input> = Vec::with_capacity(inputs.len());
        for input in inputs.drain(..) {
            let Some(to) = moved(at, &input, self.bounds) else {
                out.push(input);
                continue;
            };
            at = to;
            match out.last_mut() {
                Some(last @ (Input::Motion { .. } | Input::MotionTo { .. })) => {
                    *last = Input::MotionTo { x: to.0, y: to.1 }
                }
                _ => out.push(input),
            }
        }
        *inputs = out;
    }

    pub fn handle(&mut self, input: Input, scene: &mut Scene, wm: &mut WindowManager) -> Effect {
        match input {
            Input::Motion { dx, dy } => self.move_to(self.cursor.0 + dx, self.cursor.1 + dy, scene, wm),
            Input::MotionTo { x, y } => self.move_to(x, y, scene, wm),
            Input::Button { pressed: true } => {
                wm.pointer_down(scene, self.cursor.0, self.cursor.1);
                Effect::default()
            }
            Input::Button { pressed: false } => Effect { dropped: wm.pointer_up(), ..Effect::default() },
            // The desktop handles keys, scrolling and context menus before the seat sees input.
            Input::Key { .. }
            | Input::KeyUp { .. }
            | Input::KeysUp
            | Input::Scroll { .. }
            | Input::Pinch { .. }
            | Input::Keyboard { .. }
            | Input::PadButton { .. }
            | Input::Media(_)
            | Input::Secondary { .. } => Effect::default(),
            Input::Modifiers(mods) => {
                self.mods = mods;
                Effect::default()
            }
        }
    }

    fn clamp(&self, x: f32, y: f32) -> (f32, f32) {
        clamp(self.bounds, x, y)
    }

    fn move_to(&mut self, x: f32, y: f32, scene: &mut Scene, wm: &mut WindowManager) -> Effect {
        let to = self.clamp(x, y);
        if to == self.cursor {
            return Effect::default();
        }
        self.cursor = to;
        if wm.is_dragging() {
            wm.pointer_move(scene, to.0, to.1);
        }
        Effect { cursor_moved: true, ..Effect::default() }
    }
}

/// Make each run of scrolls going the same way in `inputs` one scroll as far as
/// all of them, so the notches that came while a frame was drawn cost one scroll.
/// Each one hit-tests the window and has its app fill in rows; one by one, a fast
/// spin of the wheel left a list little time for frames. Only the same way,
/// because back and forth at an end isn't the same as the sum; everything else
/// keeps its place and order.
pub fn merge_scrolls(inputs: &mut Vec<Input>) {
    let way = |dx: f32, dy: f32| {
        let sign = |v: f32| if v == 0.0 { 0 } else { v.signum() as i32 };
        // Which one is larger decides whether a view scrolls sideways.
        (sign(dx), sign(dy), dx.abs() > dy.abs())
    };
    inputs.dedup_by(|next, kept| match (next, kept) {
        (Input::Scroll { dx, dy }, Input::Scroll { dx: x, dy: y }) if way(*dx, *dy) == way(*x, *y) => {
            *x += *dx;
            *y += *dy;
            true
        }
        _ => false,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolls_going_the_same_way_become_one_and_nothing_else_moves() {
        let by = |dx: f32, dy: f32| Input::Scroll { dx, dy };
        let press = Input::Button { pressed: true };
        let mut inputs = vec![
            by(0.0, 15.0),
            by(0.0, 15.0),
            by(0.0, 30.0),
            // Back the other way: at the list's end this isn't the same as less down.
            by(0.0, -15.0),
            press,
            by(0.0, -15.0),
            by(0.0, -15.0),
            // Sideways, then mostly sideways, then mostly down.
            by(10.0, 0.0),
            by(10.0, 2.0),
            by(20.0, 4.0),
            by(1.0, 5.0),
        ];
        merge_scrolls(&mut inputs);
        assert_eq!(
            inputs,
            vec![
                by(0.0, 60.0),
                by(0.0, -15.0),
                press,
                by(0.0, -30.0),
                by(10.0, 0.0),
                by(30.0, 6.0),
                by(1.0, 5.0),
            ]
        );
    }
    use crate::demo;

    fn desktop() -> (Scene, WindowManager, Seat) {
        let mut scene = Scene::new();
        scene.apply_all(demo::build(1280.0, 800.0, 3));
        scene.clear_dirty();
        (scene, WindowManager::default(), Seat::new(1280.0, 800.0))
    }

    fn windows(scene: &Scene) -> Vec<NodeId> {
        scene.top_level().iter().copied().filter(|&id| id >= 1000).collect()
    }

    #[test]
    fn a_device_is_known_by_its_serial_or_else_its_port() {
        let port = "usb-0000:01:00.0-1.2/input1\n";
        assert_eq!(device_id(0xfeed, 0x6060, "A1/2\n", port), "feed:6060:A1-2");
        assert_eq!(device_id(0xfeed, 0x60, "\n", port), "feed:0060@usb-0000:01:00.0-1.2");
        assert_eq!(device_id(0, 0, "", ""), "0000:0000");
    }

    #[test]
    fn a_run_of_moves_becomes_one_to_where_it_ends_and_nothing_else_moves() {
        let (_, _, seat) = desktop();
        let start = seat.cursor();
        let down = Input::Button { pressed: true };
        let key = Input::Key { key: Key::Char('a'), mods: Mods::default() };
        let mut inputs: Vec<Input> = (0..500).map(|_| Input::Motion { dx: 1.0, dy: 0.5 }).collect();
        inputs.push(down);
        inputs.push(Input::Motion { dx: -3.0, dy: 0.0 });
        inputs.push(key);
        seat.coalesce(&mut inputs);
        let end = (start.0 + 500.0, start.1 + 250.0);
        assert_eq!(
            inputs,
            vec![Input::MotionTo { x: end.0, y: end.1 }, down, Input::Motion { dx: -3.0, dy: 0.0 }, key,],
            "a lone move is left as it is"
        );
    }

    #[test]
    fn coalesced_moves_stop_at_the_screens_edge_at_every_step() {
        let (_, _, seat) = desktop();
        let (x, y) = seat.cursor();
        // Into the left edge, then back 5: one by one that ends 5 from the edge.
        let mut inputs = vec![
            Input::Motion { dx: -5000.0, dy: 0.0 },
            Input::Motion { dx: 5.0, dy: 0.0 },
            Input::MotionTo { x: 2000.0, y: y + 1.0 },
            Input::Motion { dx: -10.0, dy: 0.0 },
        ];
        let mut one_by_one = Seat::new(1280.0, 800.0);
        one_by_one.cursor = (x, y);
        let (mut scene, mut wm, _) = desktop();
        for i in &inputs {
            one_by_one.handle(*i, &mut scene, &mut wm);
        }
        seat.coalesce(&mut inputs);
        let (ex, ey) = one_by_one.cursor();
        assert_eq!(inputs, vec![Input::MotionTo { x: ex, y: ey }]);
        assert_eq!((ex, ey), (1279.0 - 10.0, y + 1.0));
    }

    #[test]
    fn relative_motion_stays_on_screen() {
        let (mut scene, mut wm, mut seat) = desktop();
        seat.handle(Input::Motion { dx: -5000.0, dy: 5000.0 }, &mut scene, &mut wm);
        assert_eq!(seat.cursor(), (0.0, 799.0));
        // Pushing further against the edge moves nothing.
        let effect = seat.handle(Input::Motion { dx: -1.0, dy: 1.0 }, &mut scene, &mut wm);
        assert_eq!(effect, Effect::default());
        seat.set_bounds(640.0, 480.0);
        assert_eq!(seat.cursor(), (0.0, 479.0));
    }

    #[test]
    fn dragging_a_title_bar_moves_the_window_and_reports_the_drop() {
        let (mut scene, mut wm, mut seat) = desktop();
        let top = *windows(&scene).last().unwrap();
        let r = scene.local_rect(top).unwrap();
        let grab = (r.x + 150.0, r.y + 10.0);

        seat.handle(Input::MotionTo { x: grab.0, y: grab.1 }, &mut scene, &mut wm);
        seat.handle(Input::Button { pressed: true }, &mut scene, &mut wm);
        // A mouse and a tablet drive the same drag.
        seat.handle(Input::Motion { dx: 40.0, dy: 20.0 }, &mut scene, &mut wm);
        let moved = seat.handle(Input::MotionTo { x: grab.0 + 100.0, y: grab.1 + 60.0 }, &mut scene, &mut wm);
        assert!(moved.cursor_moved);
        assert!(scene.is_dirty());
        let up = seat.handle(Input::Button { pressed: false }, &mut scene, &mut wm);
        assert_eq!(up.dropped, Some(top));

        let after = scene.local_rect(top).unwrap();
        assert_eq!((after.x, after.y), (r.x + 100.0, r.y + 60.0));
    }

    #[test]
    fn clicking_without_a_drag_drops_nothing() {
        let (mut scene, mut wm, mut seat) = desktop();
        seat.handle(Input::MotionTo { x: 5.0, y: 700.0 }, &mut scene, &mut wm); // empty desktop
        seat.handle(Input::Button { pressed: true }, &mut scene, &mut wm);
        let up = seat.handle(Input::Button { pressed: false }, &mut scene, &mut wm);
        assert_eq!(up.dropped, None);
        assert!(!scene.is_dirty());
    }

    #[test]
    fn next_window_visits_every_window_in_turn() {
        let (mut scene, mut wm, _) = desktop();
        let start = windows(&scene);
        let mut raised = Vec::new();
        for _ in 0..start.len() {
            raised.push(wm.raise_next(&mut scene).unwrap());
        }
        assert_eq!(raised, start, "each press raises the bottom-most window");
        assert_eq!(windows(&scene), start, "a full cycle restores the stacking order");
        // Previous undoes next, wherever it is in the cycle.
        wm.raise_next(&mut scene);
        wm.raise_next(&mut scene);
        wm.raise_previous(&mut scene);
        wm.raise_previous(&mut scene);
        assert_eq!(windows(&scene), start);
        let back: Vec<NodeId> = start.iter().map(|_| wm.raise_previous(&mut scene).unwrap()).collect();
        assert_eq!(back, [start[1], start[0], start[2]], "each press goes one window back");
        assert_eq!(windows(&scene), start);
    }

    #[test]
    fn keysyms_map_to_keys() {
        // Ctrl-A: xkb gives U+0001, but the key is still `a`.
        assert_eq!(key_from_keysym(0x61, 0x01), Some(Key::Char('a')));
        assert_eq!(key_from_keysym(0xff09, 0), Some(Key::Tab));
        assert_eq!(key_from_keysym(0xfe20, 0), Some(Key::Tab));
        assert_eq!(key_from_keysym(0xff51, 0), Some(Key::Left));
        assert_eq!(key_from_keysym('a' as u32, 'a' as u32), Some(Key::Char('a')));
        assert_eq!(key_from_keysym('A' as u32, 'A' as u32), Some(Key::Char('A')));
        assert_eq!(key_from_keysym(0x20ac, 0x20ac), Some(Key::Char('€')));
        assert_eq!(key_from_keysym(0xffe1, 0), None, "Shift alone types nothing");
    }

    #[test]
    fn media_keysyms_map_to_media_keys() {
        assert_eq!(media_from_keysym(0x1008_ff14), Some(MediaKey::PlayPause));
        assert_eq!(media_from_keysym(0x1008_ff17), Some(MediaKey::Next));
        assert_eq!(media_from_keysym(0x1008_ff16), Some(MediaKey::Previous));
        assert_eq!(media_from_keysym(0x1008_ff13), Some(MediaKey::VolumeUp));
        assert_eq!(media_from_keysym(0x1008_ff02), Some(MediaKey::BrightnessUp));
        assert_eq!(media_from_keysym(0x1008_ff03), Some(MediaKey::BrightnessDown));
        assert_eq!(media_from_keysym(0x1008_ff12), Some(MediaKey::Mute));
        assert_eq!(media_from_keysym('a' as u32), None);
        // Media keys type nothing, so they never reach apps as keys.
        assert_eq!(key_from_keysym(0x1008_ff14, 0), None);
    }

    #[test]
    fn the_scroll_speed_is_a_number_within_bounds() {
        use serde_json::json;
        assert_eq!(scroll_speed(None), 1.0);
        assert_eq!(scroll_speed(Some(&json!("fast"))), 1.0);
        assert_eq!(scroll_speed(Some(&json!(2.5))), 2.5);
        assert_eq!(scroll_speed(Some(&json!(0))), SCROLL_SPEEDS.0);
        assert_eq!(scroll_speed(Some(&json!(100))), SCROLL_SPEEDS.1);
    }

    #[test]
    fn the_pointer_speed_is_a_number_within_bounds_or_the_devices_own() {
        use serde_json::json;
        let speed = |v| PointerMotion::from_settings(Some(&v), None).speed;
        assert_eq!(PointerMotion::from_settings(None, None), PointerMotion::default());
        assert_eq!(speed(json!(0.5)), Some(0.5));
        assert_eq!(speed(json!(0)), Some(0.0));
        assert_eq!(speed(json!(-7)), Some(POINTER_SPEEDS.0));
        assert_eq!(speed(json!(7)), Some(POINTER_SPEEDS.1));
        assert_eq!(speed(json!("fast")), None);
        assert_eq!(speed(json!(null)), None);
    }

    #[test]
    fn the_pointer_acceleration_is_adaptive_flat_or_the_devices_own() {
        use serde_json::json;
        let acceleration = |v| PointerMotion::from_settings(None, Some(&v)).acceleration;
        assert_eq!(acceleration(json!("adaptive")), Some(PointerAcceleration::Adaptive));
        assert_eq!(acceleration(json!("flat")), Some(PointerAcceleration::Flat));
        assert_eq!(acceleration(json!("Flat")), None);
        assert_eq!(acceleration(json!(true)), None);
    }

    /// The same key is Mod or Sys by the user's choice; what it does to the caret
    /// doesn't change, but a letter with Mod never types.
    #[test]
    fn modifiers_mean_what_the_user_chose() {
        let ctrl = Mods { ctrl: true, ..Mods::default() };
        let alt = Mods { alt: true, ..Mods::default() };
        assert_eq!(chord(Key::Char('c'), ctrl, ModKeys::MAC).to_string(), "Sys+C");
        assert_eq!(chord(Key::Char('c'), ctrl, ModKeys::PC).to_string(), "Mod+C");
        for keys in [ModKeys::MAC, ModKeys::PC] {
            assert!(ctrl.typing(keys).word && ctrl.typing(keys).emacs && ctrl.typing(keys).command);
            assert!(alt.typing(keys).word && !alt.typing(keys).command, "Option types accents");
        }
        let alt_mod = ModKeys::new(ModKey::Alt, ModKey::Ctrl).unwrap();
        assert!(alt.typing(alt_mod).command);
        assert!(ctrl.control_character(ChordKey::Char('c')));
        assert!(!ctrl.control_character(ChordKey::Left));
        assert!(!Mods { shift: true, ..ctrl }.control_character(ChordKey::Char('c')));
    }

    #[test]
    fn a_key_comes_up_as_what_it_was_pressed_as() {
        let mut down = KeysDown::default();
        assert_eq!(down.press(45, Key::Char('K')), None);
        assert_eq!(down.press(65, Key::Char(' ')), None);
        assert_eq!(down.get(&45), Some(Key::Char('K')));
        assert_eq!(down.release(&45), Some(Key::Char('K')), "though Shift is up by now");
        assert_eq!(down.release(&45), None);
        // Its release was lost: it comes up as it's pressed again.
        assert_eq!(down.press(65, Key::Char(' ')), Some(Key::Char(' ')));
        down.clear();
        assert_eq!(down.release(&65), None);
    }
}
