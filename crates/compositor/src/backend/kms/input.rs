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
use input::event::pointer::{Axis, ButtonState, PointerScrollEvent};
use input::event::{DeviceEvent, EventTrait, GestureEvent, KeyboardEvent, PointerEvent};
use input::{DeviceCapability, Libinput, LibinputInterface};
use xkbcommon::xkb;

use crate::desktop::Connected;
use crate::input::{Input, Mods, key_from_keysym, media_from_keysym};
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
    /// The keyboards and pads there are, by the kernel's name for each (`event3`).
    connected: Vec<(String, Connected)>,
    /// Whether they changed since [`Devices::take_connected`] last gave them.
    changed: bool,
    /// The numbers of those that are macro pads.
    pads: Vec<u32>,
    /// The number the next one gets, and the one last typed on.
    next: u32,
    typed_on: Option<u32>,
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
            connected: Vec::new(),
            changed: false,
            pads: Vec::new(),
            next: 0,
            typed_on: None,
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

    /// When the key held next repeats, if one is: wake by then.
    pub fn next_repeat(&self) -> Option<Instant> {
        self.repeat.next_at()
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
                    let device = e.device();
                    log::info!("input: added {} ({})", device.name(), capabilities(&device));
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
                    let before = self.connected.len();
                    self.connected.retain(|(sysname, _)| sysname != device.sysname());
                    self.changed |= self.connected.len() != before;
                }
                input::Event::Pointer(PointerEvent::Motion(m)) => {
                    out.push(Input::Motion { dx: m.dx() as f32, dy: m.dy() as f32 });
                }
                input::Event::Pointer(PointerEvent::MotionAbsolute(m)) => out.push(Input::MotionTo {
                    x: m.absolute_x_transformed(screen.0) as f32,
                    y: m.absolute_y_transformed(screen.1) as f32,
                }),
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
                input::Event::Keyboard(KeyboardEvent::Key(k)) => {
                    let code = xkb::Keycode::new(k.key() + EVDEV_TO_XKB);
                    let pressed = k.key_state() == KeyState::Pressed;
                    let device = k.device();
                    let number =
                        self.connected.iter().find(|(s, _)| s == device.sysname()).map(|(_, c)| c.number);
                    if let Some(device) = number.filter(|n| self.pads.contains(n)) {
                        if pressed {
                            out.push(Input::PadButton { device, code: k.key() });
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
                            out.push(Input::Key { key, mods });
                            // Keys the keymap says repeat (not modifiers, not
                            // Caps Lock) start the timer, taking over from any held.
                            if self.keyboard.get_keymap().key_repeats(code) {
                                self.repeat.press(code.raw(), Instant::now());
                            }
                        }
                    } else {
                        self.repeat.release(code.raw());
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
    ];
    let found: Vec<&str> =
        names.iter().filter(|(cap, _)| device.has_capability(*cap)).map(|(_, name)| *name).collect();
    if found.is_empty() { "no capabilities the compositor uses".into() } else { found.join(", ") }
}
