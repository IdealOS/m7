//! Keyboard and pointer devices through libinput, with keymaps from xkbcommon.
//!
//! libinput finds devices through udev (so a keyboard plugged in later works),
//! handles pointer acceleration and tablets, and hands over raw key codes;
//! xkbcommon turns those into keysyms with the configured layout. The result is
//! the backend-independent [`Input`] the seat understands.

use std::fs::{File, OpenOptions};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

use input::event::gesture::{GesturePinchEvent, GesturePinchEventTrait};
use input::event::keyboard::{KeyState, KeyboardEventTrait};
use input::event::pointer::{Axis, ButtonState, PointerEventTrait, PointerScrollEvent};
use input::event::switch::{Switch, SwitchState};
use input::event::{DeviceEvent, EventTrait, GestureEvent, KeyboardEvent, PointerEvent, SwitchEvent};
use input::{AccelProfile, DeviceCapability, Libinput, LibinputInterface};
use xkbcommon::xkb;

use crate::desktop::Connected;
use crate::input::{
    Input, Key, KeysDown, Mods, PointerAcceleration, PointerMotion, key_from_keysym, media_from_keysym,
};
use crate::key_repeat::Repeater;

/// Pixels one wheel click scrolls.
const WHEEL_STEP: f64 = 48.0;

/// `BTN_LEFT` and `BTN_RIGHT` from linux/input-event-codes.h.
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
/// XKB key codes are evdev key codes plus 8, a legacy of X11.
const EVDEV_TO_XKB: u32 = 8;

/// Opens the device nodes libinput asks for. The compositor runs as root, so no
/// privilege broker (logind, seatd) is involved.
struct Opener;

impl LibinputInterface for Opener {
    fn open_restricted(&mut self, path: &Path, flags: i32) -> Result<OwnedFd, i32> {
        let access = flags & libc::O_ACCMODE;
        OpenOptions::new()
            .custom_flags(flags)
            .read(access == libc::O_RDONLY || access == libc::O_RDWR)
            .write(access == libc::O_WRONLY || access == libc::O_RDWR)
            .open(path)
            .map(OwnedFd::from)
            .map_err(|e| e.raw_os_error().unwrap_or(libc::EIO))
    }

    fn close_restricted(&mut self, fd: OwnedFd) {
        drop(File::from(fd));
    }
}

pub struct Devices {
    libinput: Libinput,
    context: xkb::Context,
    keyboard: xkb::State,
    /// Caps Lock is another Control key (XKB's `ctrl:nocaps` option).
    caps_lock_control: bool,
    /// The modifiers last reported, to report them again only when they change.
    mods: Mods,
    /// How far the pinch going on has spread, since it began (libinput reports
    /// that; the compositor wants each step).
    pinch: f64,
    /// The key held, repeating (libinput reports no repeats; see [`crate::key_repeat`]).
    repeat: Repeater,
    /// The keys down, by XKB code.
    down: KeysDown<u32>,
    /// The keyboards and pads there are, by the kernel's name for each (`event3`).
    connected: Vec<(String, Connected)>,
    /// Whether they changed since [`Devices::take_connected`] last gave them.
    changed: bool,
    /// The laptop's lid closed (true) or opened since [`Devices::take_lid`].
    lid: Option<bool>,
    /// The numbers of those that are macro pads.
    pads: Vec<u32>,
    /// The number the next one gets, and the one last typed on.
    next: u32,
    typed_on: Option<u32>,
    /// The devices whose motion libinput accelerates (mice, touchpads), to set up
    /// again when the user changes how they move the pointer.
    pointers: Vec<input::Device>,
    /// How they're to, for those plugged in later too.
    motion: PointerMotion,
    /// Whether tapping a touchpad clicks.
    tap_to_click: bool,
    /// The kernel's stamp on the oldest pointer move read since
    /// [`Devices::take_moved`]: microseconds on `CLOCK_MONOTONIC`.
    moved: Option<u64>,
}

impl Devices {
    /// Open every input device on `seat` (normally `seat0`) and compile the keymap.
    /// The layout follows `XKB_DEFAULT_LAYOUT` and friends, defaulting to US.
    pub fn open(seat: &str) -> Result<Devices, String> {
        let mut libinput = Libinput::new_with_udev(Opener);
        libinput.udev_assign_seat(seat).map_err(|()| format!("libinput: cannot assign {seat}"))?;
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let keymap = keymap(&context, false)?;
        Ok(Devices {
            libinput,
            context,
            keyboard: xkb::State::new(&keymap),
            caps_lock_control: false,
            mods: Mods::default(),
            pinch: 1.0,
            repeat: Repeater::default(),
            down: KeysDown::default(),
            connected: Vec::new(),
            changed: false,
            lid: None,
            pads: Vec::new(),
            next: 0,
            typed_on: None,
            pointers: Vec::new(),
            motion: PointerMotion::default(),
            tap_to_click: true,
            moved: None,
        })
    }

    /// Make Caps Lock another Control key, or Caps Lock again
    /// (`input.caps_lock_is_control`). The keymap is compiled again, with
    /// XKB's `ctrl:nocaps` option or without it, only when that changes; keys
    /// held as it changes count as let go.
    pub fn set_caps_lock_control(&mut self, on: bool) {
        if on == self.caps_lock_control {
            return;
        }
        match keymap(&self.context, on) {
            Ok(k) => {
                self.keyboard = xkb::State::new(&k);
                self.repeat.stop();
                self.caps_lock_control = on;
                log::info!("input: Caps Lock is {}", if on { "another Control key" } else { "Caps Lock" });
            }
            Err(e) => log::warn!("input: {e}; Caps Lock stays as it was"),
        }
    }

    /// Whether the lid was closed (true) or opened, if it moved since last asked.
    pub fn take_lid(&mut self) -> Option<bool> {
        self.lid.take()
    }

    /// The keyboards and pads there are, if they changed since last asked.
    pub fn take_connected(&mut self) -> Option<Vec<Connected>> {
        std::mem::take(&mut self.changed).then(|| self.connected.iter().map(|(_, c)| c.clone()).collect())
    }

    /// Which devices are macro pads, by number: their keys are sent as
    /// [`Input::PadButton`]. Keys held as that changes count as let go.
    pub fn set_pads(&mut self, pads: Vec<u32>) {
        if pads != self.pads {
            self.keyboard = xkb::State::new(&self.keyboard.get_keymap());
            self.repeat.stop();
            self.pads = pads;
        }
    }

    /// How long a key is held before it repeats, and how many times a second
    /// (`input.key_repeat_delay`, `input.key_repeat_rate`).
    pub fn set_key_repeat(&mut self, delay: Duration, rate: f32) {
        if (delay, rate) != (self.repeat.delay(), self.repeat.rate()) {
            self.repeat.set(delay, rate);
        }
    }

    /// How mice and touchpads move the pointer (`input.pointer_speed`,
    /// `input.pointer_acceleration`): those there are now, and any plugged in later.
    pub fn set_pointer_motion(&mut self, motion: PointerMotion) {
        if motion != self.motion {
            self.motion = motion;
            for device in &mut self.pointers {
                set_motion(device, motion);
            }
        }
    }

    /// Whether tapping a touchpad clicks (`input.tap_to_click`): those there are now, and
    /// any plugged in later.
    pub fn set_tap_to_click(&mut self, on: bool) {
        if on != self.tap_to_click {
            self.tap_to_click = on;
            for device in &mut self.pointers {
                set_tap(device, on);
            }
        }
    }

    /// When the key held next repeats, if one is: wake by then.
    pub fn next_repeat(&self) -> Option<Instant> {
        self.repeat.next_at()
    }

    /// The key repeating, as it was pressed.
    pub fn repeating(&self) -> Option<Key> {
        self.down.get(&self.repeat.code()?)
    }

    /// The held key stops repeating (the keyboard went to another window).
    pub fn stop_repeat(&mut self) {
        self.repeat.stop();
    }

    /// Append the held key again to `out` if it's due by `now`, as the keymap
    /// reads it now: with the modifiers held now (let go of Shift and the
    /// repeats are lower case).
    pub fn repeat(&mut self, now: Instant, out: &mut Vec<Input>) {
        let Some(code) = self.repeat.due(now) else { return };
        let code = xkb::Keycode::new(code);
        let sym = self.keyboard.key_get_one_sym(code);
        match key_from_keysym(sym.raw(), xkb::keysym_to_utf32(sym)) {
            Some(key) => out.push(Input::Key { key, mods: self.mods }),
            None => self.repeat.stop(),
        }
    }

    /// How long ago the mouse made the oldest move read since this was last asked.
    pub fn take_moved(&mut self) -> Option<Duration> {
        let at = Duration::from_micros(self.moved.take()?);
        Some(monotonic().saturating_sub(at))
    }

    /// Readable when libinput has events; poll it with the display.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.libinput.as_fd()
    }

    /// Read every pending event, appending the ones the compositor acts on to `out`.
    /// `screen` maps absolute devices (tablets, QEMU's pointer) to pixels.
    pub fn read(&mut self, screen: (u32, u32), out: &mut Vec<Input>) -> Result<(), String> {
        self.libinput.dispatch().map_err(|e| format!("libinput dispatch: {e}"))?;
        for event in &mut self.libinput {
            match event {
                input::Event::Device(DeviceEvent::Added(e)) => {
                    let mut device = e.device();
                    log::info!("input: added {} ({})", device.name(), capabilities(&device));
                    if device.config_accel_is_available() {
                        // Unset, it's as libinput set it up already.
                        if self.motion != PointerMotion::default() {
                            set_motion(&mut device, self.motion);
                        }
                        set_tap(&mut device, self.tap_to_click);
                        self.pointers.push(device.clone());
                    }
                    if device.has_capability(DeviceCapability::Keyboard) && !is_tv(&device) {
                        let found = Connected {
                            number: self.next,
                            id: device_id(&device),
                            name: device.name().into_owned(),
                        };
                        self.connected.push((device.sysname().to_owned(), found));
                        self.next += 1;
                        self.changed = true;
                    }
                }
                input::Event::Device(DeviceEvent::Removed(e)) => {
                    let device = e.device();
                    log::info!("input: removed {}", device.name());
                    self.pointers.retain(|d| *d != device);
                    let before = self.connected.len();
                    self.connected.retain(|(sysname, _)| sysname != device.sysname());
                    self.changed |= self.connected.len() != before;
                }
                input::Event::Pointer(PointerEvent::Motion(m)) => {
                    self.moved.get_or_insert(m.time_usec());
                    out.push(Input::Motion { dx: m.dx() as f32, dy: m.dy() as f32 });
                }
                input::Event::Pointer(PointerEvent::MotionAbsolute(m)) => {
                    self.moved.get_or_insert(m.time_usec());
                    out.push(Input::MotionTo {
                        x: m.absolute_x_transformed(screen.0) as f32,
                        y: m.absolute_y_transformed(screen.1) as f32,
                    });
                }
                input::Event::Pointer(PointerEvent::Button(b)) if b.button() == BTN_LEFT => {
                    out.push(Input::Button { pressed: b.button_state() == ButtonState::Pressed });
                }
                input::Event::Pointer(PointerEvent::Button(b)) if b.button() == BTN_RIGHT => {
                    out.push(Input::Secondary { pressed: b.button_state() == ButtonState::Pressed });
                }
                input::Event::Pointer(PointerEvent::ScrollWheel(e)) => {
                    let v = |axis| {
                        if e.has_axis(axis) { e.scroll_value_v120(axis) / 120.0 * WHEEL_STEP } else { 0.0 }
                    };
                    out.push(Input::Scroll { dx: v(Axis::Horizontal) as f32, dy: v(Axis::Vertical) as f32 });
                }
                input::Event::Pointer(PointerEvent::ScrollFinger(e)) => {
                    let v = |axis| if e.has_axis(axis) { e.scroll_value(axis) } else { 0.0 };
                    out.push(Input::Scroll { dx: v(Axis::Horizontal) as f32, dy: v(Axis::Vertical) as f32 });
                }
                input::Event::Pointer(PointerEvent::ScrollContinuous(e)) => {
                    let v = |axis| if e.has_axis(axis) { e.scroll_value(axis) } else { 0.0 };
                    out.push(Input::Scroll { dx: v(Axis::Horizontal) as f32, dy: v(Axis::Vertical) as f32 });
                }
                input::Event::Gesture(GestureEvent::Pinch(GesturePinchEvent::Begin(_))) => self.pinch = 1.0,
                input::Event::Gesture(GestureEvent::Pinch(GesturePinchEvent::Update(e))) => {
                    let scale = e.scale();
                    if scale > 0.0 && self.pinch > 0.0 {
                        out.push(Input::Pinch { scale: (scale / self.pinch) as f32 });
                    }
                    self.pinch = scale;
                }
                input::Event::Switch(SwitchEvent::Toggle(e)) if e.switch() == Some(Switch::Lid) => {
                    self.lid = Some(e.switch_state() == SwitchState::On);
                }
                input::Event::Keyboard(KeyboardEvent::Key(k)) => {
                    let code = xkb::Keycode::new(k.key() + EVDEV_TO_XKB);
                    let pressed = k.key_state() == KeyState::Pressed;
                    let device = k.device();
                    let number =
                        self.connected.iter().find(|(s, _)| s == device.sysname()).map(|(_, c)| c.number);
                    if let Some(device) = number.filter(|n| self.pads.contains(n)) {
                        if pressed {
                            out.push(Input::PadButton { device, code: k.key() });
                        } else if let Some(key) = self.down.release(&code.raw()) {
                            // Pressed before it was a pad.
                            out.push(Input::KeyUp { key });
                        }
                        continue;
                    }
                    if let Some(device) = number.filter(|_| pressed && number != self.typed_on) {
                        self.typed_on = number;
                        out.push(Input::Keyboard { device });
                    }
                    if pressed {
                        // Look up the symbol before updating, so a modifier's own
                        // press doesn't count toward itself. The character comes from
                        // the keysym, so Ctrl+C still reads as "c".
                        let sym = self.keyboard.key_get_one_sym(code);
                        let mods = Mods {
                            ctrl: modifier(&self.keyboard, xkb::MOD_NAME_CTRL),
                            alt: modifier(&self.keyboard, xkb::MOD_NAME_ALT),
                            shift: modifier(&self.keyboard, xkb::MOD_NAME_SHIFT),
                            logo: modifier(&self.keyboard, xkb::MOD_NAME_LOGO),
                        };
                        if let Some(media) = media_from_keysym(sym.raw()) {
                            out.push(Input::Media(media));
                        } else if let Some(key) = key_from_keysym(sym.raw(), xkb::keysym_to_utf32(sym)) {
                            if let Some(key) = self.down.press(code.raw(), key) {
                                out.push(Input::KeyUp { key });
                            }
                            out.push(Input::Key { key, mods });
                            // Keys the keymap says repeat (not modifiers, not
                            // Caps Lock) start the timer, taking over from any held.
                            if self.keyboard.get_keymap().key_repeats(code) {
                                self.repeat.press(code.raw(), Instant::now());
                            }
                        }
                    } else {
                        self.repeat.release(code.raw());
                        if let Some(key) = self.down.release(&code.raw()) {
                            out.push(Input::KeyUp { key });
                        }
                    }
                    let direction = if pressed { xkb::KeyDirection::Down } else { xkb::KeyDirection::Up };
                    self.keyboard.update_key(code, direction);
                    let mods = Mods {
                        ctrl: modifier(&self.keyboard, xkb::MOD_NAME_CTRL),
                        alt: modifier(&self.keyboard, xkb::MOD_NAME_ALT),
                        shift: modifier(&self.keyboard, xkb::MOD_NAME_SHIFT),
                        logo: modifier(&self.keyboard, xkb::MOD_NAME_LOGO),
                    };
                    if mods != self.mods {
                        self.mods = mods;
                        out.push(Input::Modifiers(mods));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// The time on the clock the kernel stamps input events with (libinput asks it for
/// `CLOCK_MONOTONIC`).
fn monotonic() -> Duration {
    let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `now` is a valid timespec to write to, and the clock always exists.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) };
    Duration::new(now.tv_sec as u64, now.tv_nsec as u32)
}

/// The keymap: the layout from `XKB_DEFAULT_LAYOUT` and friends (US by
/// default), with Caps Lock as Control if `caps_lock_control`.
fn keymap(context: &xkb::Context, caps_lock_control: bool) -> Result<xkb::Keymap, String> {
    let options = caps_lock_control.then(|| "ctrl:nocaps".to_owned());
    xkb::Keymap::new_from_names(context, "", "", "", "", options, xkb::COMPILE_NO_FLAGS)
        .ok_or_else(|| "xkbcommon: cannot compile the keymap (is xkeyboard-config installed?)".to_owned())
}

fn modifier(keyboard: &xkb::State, name: &str) -> bool {
    keyboard.mod_name_is_active(name, xkb::STATE_MODS_EFFECTIVE)
}

/// Set how `device` moves the pointer, its own way for what `motion` leaves to it.
/// What it can't do is logged, and stays as it was.
fn set_motion(device: &mut input::Device, motion: PointerMotion) {
    let profile = profile_for(
        motion.acceleration,
        &device.config_accel_profiles(),
        device.config_accel_default_profile(),
    );
    // The profile first: changing it makes libinput's motion filter anew.
    match profile {
        Some(p) if device.config_accel_profile() != Some(p) => {
            if let Err(e) = device.config_accel_set_profile(p) {
                log::warn!("input: cannot make {}'s acceleration {p:?}: {e:?}", device.name());
            }
        }
        Some(_) => {}
        None => {
            if let Some(wanted) = motion.acceleration {
                log::info!("input: {} has no {wanted:?} acceleration", device.name());
            }
        }
    }
    let speed = motion.speed.unwrap_or_else(|| device.config_accel_default_speed());
    if let Err(e) = device.config_accel_set_speed(speed) {
        log::warn!("input: cannot set {}'s pointer speed to {speed}: {e:?}", device.name());
    }
    log::info!(
        "input: {} moves the pointer at speed {}, acceleration {:?}",
        device.name(),
        device.config_accel_speed(),
        device.config_accel_profile()
    );
}

/// Have a tap on `device` click, if it's one that can tell (a touchpad): one finger the
/// main button, two the secondary, three the middle, which is libinput's usual way.
fn set_tap(device: &mut input::Device, on: bool) {
    if device.config_tap_finger_count() == 0 {
        return;
    }
    match device.config_tap_set_enabled(on) {
        Ok(()) => {
            let taps = if on { "clicks" } else { "doesn't click" };
            log::info!("input: tapping {} {taps}", device.name());
        }
        Err(e) => log::warn!("input: cannot set tapping {} to {on}: {e:?}", device.name()),
    }
}

/// The libinput profile for the acceleration `wanted`, or a device's `usual` one
/// if the user hasn't said. `None` if the device doesn't have it among those it `has`.
fn profile_for(
    wanted: Option<PointerAcceleration>,
    has: &[AccelProfile],
    usual: Option<AccelProfile>,
) -> Option<AccelProfile> {
    let profile = match wanted {
        Some(PointerAcceleration::Adaptive) => Some(AccelProfile::Adaptive),
        Some(PointerAcceleration::Flat) => Some(AccelProfile::Flat),
        None => usual,
    };
    profile.filter(|p| has.contains(p))
}

/// Whether `device` is an HDMI port, which sends the keys of the TV's remote: to the
/// kernel that's a keyboard, but there's none to set up.
fn is_tv(device: &input::Device) -> bool {
    const BUS_CEC: &str = "001e";
    let bus = format!("/sys/class/input/{}/device/id/bustype", device.sysname());
    std::fs::read_to_string(bus).is_ok_and(|b| b.trim() == BUS_CEC)
}

/// What `device` is called each time it's plugged in, from what the kernel says of
/// it under `/sys`.
fn device_id(device: &input::Device) -> String {
    let says = |what: &str| {
        std::fs::read_to_string(format!("/sys/class/input/{}/device/{what}", device.sysname()))
            .unwrap_or_default()
    };
    crate::input::device_id(device.id_vendor(), device.id_product(), &says("uniq"), &says("phys"))
}

fn capabilities(device: &input::Device) -> String {
    let names = [
        (DeviceCapability::Keyboard, "keyboard"),
        (DeviceCapability::Pointer, "pointer"),
        (DeviceCapability::Touch, "touch"),
        (DeviceCapability::TabletTool, "tablet"),
        (DeviceCapability::Switch, "switch"),
    ];
    let found: Vec<&str> =
        names.iter().filter(|(cap, _)| device.has_capability(*cap)).map(|(_, name)| *name).collect();
    if found.is_empty() { "no capabilities the compositor uses".into() } else { found.join(", ") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_gets_the_profile_asked_for_if_it_has_it() {
        use AccelProfile::{Adaptive, Flat};
        let both = [Flat, Adaptive];
        assert_eq!(profile_for(Some(PointerAcceleration::Flat), &both, Some(Adaptive)), Some(Flat));
        assert_eq!(profile_for(Some(PointerAcceleration::Adaptive), &both, Some(Flat)), Some(Adaptive));
        assert_eq!(profile_for(None, &both, Some(Adaptive)), Some(Adaptive), "unset: its own");
        assert_eq!(profile_for(Some(PointerAcceleration::Flat), &[Adaptive], Some(Adaptive)), None);
        assert_eq!(profile_for(None, &[], None), None);
    }
}
