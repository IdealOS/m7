//! The Mac's own mouse and keyboard: an event tap that shows [`Machine`] what they do,
//! the pointer it freezes, and the permission macOS asks for.
//!
//! The tap is there only while a device is connected, on a thread of its own. macOS waits
//! for its answer to each event, so it never waits for the network: it takes the machine's
//! lock, which nobody holds for long, and nothing else.
//!
//! If the app dies, macOS takes the tap away, and shows and frees the pointer.

use std::cell::{Cell, RefCell};
use std::ffi::{CStr, c_char, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use core_foundation::base::TCFType;
use core_foundation::boolean::CFBoolean;
use core_foundation::data::{CFData, CFDataRef};
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::runloop::{CFRunLoop, kCFRunLoopCommonModes, kCFRunLoopDefaultMode};
use core_foundation::string::{CFString, CFStringRef};
use core_graphics::display::{CGDisplay, CGPoint};
use core_graphics::event::{
    CGEvent, CGEventFlags, CGEventTap, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement,
    CGEventType, CallbackResult, EventField, KeyCode,
};
use objc2_foundation::{NSActivityOptions, NSProcessInfo, ns_string};
use protocol::scene::{InputButton, InputMods};

use super::machine::{Happened, Layout, Rect, Strips, Verdict};
use super::{Hands, Shared, Watching, strip};

/// How often the clock is looked at while the pointer is away, and while it isn't.
const SOON: f64 = 0.05;
const IDLE: f64 = 0.5;

/// Runs something on the main thread, the only one macOS tells the keyboard layout.
pub type OnMain = Box<dyn Fn(Box<dyn FnOnce() + Send>) + Send + Sync>;

pub struct Mac {
    on_main: Arc<OnMain>,
    /// The keyboard layout in use, as `UCKeyTranslate` takes it.
    layout: Arc<RwLock<Vec<u64>>>,
}

impl Mac {
    pub fn new(on_main: OnMain) -> Mac {
        Mac { on_main: Arc::new(on_main), layout: Arc::default() }
    }
}

impl Hands for Mac {
    fn trusted(&self) -> bool {
        unsafe { AXIsProcessTrusted() != 0 }
    }

    fn ask(&self) {
        // This puts the app in the list, for the user to switch on.
        unsafe {
            let prompt = CFString::wrap_under_get_rule(kAXTrustedCheckOptionPrompt);
            let options = CFDictionary::from_CFType_pairs(&[(prompt, CFBoolean::true_value())]);
            AXIsProcessTrustedWithOptions(options.as_concrete_TypeRef());
        }
        let pane = "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";
        if let Err(e) = std::process::Command::new("/usr/bin/open").arg(pane).status() {
            log::warn!("System Settings: {e}");
        }
    }

    fn watch(&self, shared: Arc<Shared>) -> Result<Box<dyn Watching>, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let (tell, told) = mpsc::sync_channel(1);
        let tap = Tap {
            shared,
            grabbed: Cell::new(false),
            strips: RefCell::default(),
            on_main: self.on_main.clone(),
            keys: RefCell::new(Keys { layout: self.layout.clone(), caps: false, kind: 0, accent: 0 }),
        };
        let stopped = stop.clone();
        let thread = std::thread::Builder::new()
            .name("control-tap".into())
            .spawn(move || tap.run(&stopped, tell))
            .map_err(|e| e.to_string())?;
        match told.recv() {
            Ok(Some(run_loop)) => Ok(Box::new(Watch { stop, run_loop, thread: Some(thread) })),
            _ => Err("macOS didn't let the app watch the mouse and keyboard.".into()),
        }
    }
}

/// Leaves the Mac's mouse and keyboard alone, to try the rest on a Mac someone's using.
pub struct HandsOff;

impl Hands for HandsOff {
    fn trusted(&self) -> bool {
        true
    }

    fn ask(&self) {}

    fn watch(&self, _: Arc<Shared>) -> Result<Box<dyn Watching>, String> {
        Ok(Box::new(HandsOff))
    }
}

impl Watching for HandsOff {
    fn nudge(&self) {}
}

/// The tap's thread. Dropping this ends it, and gives the Mac its input back.
struct Watch {
    stop: Arc<AtomicBool>,
    run_loop: CFRunLoop,
    thread: Option<JoinHandle<()>>,
}

impl Watching for Watch {
    fn nudge(&self) {
        // Lost if the thread isn't waiting just then, but it never waits long.
        self.run_loop.stop();
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.nudge();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Tap {
    shared: Arc<Shared>,
    /// Whether the pointer is frozen and hidden now.
    grabbed: Cell<bool>,
    /// The strips on screen now.
    strips: RefCell<Strips>,
    on_main: Arc<OnMain>,
    keys: RefCell<Keys>,
}

impl Tap {
    fn run(self, stop: &AtomicBool, tell: SyncSender<Option<CFRunLoop>>) {
        // The app is in the background while it's of use, where macOS would slow it down,
        // and the device's pointer with it (App Nap). The Mac may still go to sleep.
        let info = NSProcessInfo::processInfo();
        let prompt = NSActivityOptions::UserInitiatedAllowingIdleSystemSleep;
        let prompt = prompt | NSActivityOptions::LatencyCritical;
        let reason = ns_string!("Sharing the mouse and keyboard");
        let activity = info.beginActivityWithOptions_reason(prompt, reason);
        self.watch(stop, tell);
        // SAFETY: it's the one begun above, ended once.
        unsafe { info.endActivity(&activity) };
    }

    fn watch(self, stop: &AtomicBool, tell: SyncSender<Option<CFRunLoop>>) {
        let tap = std::rc::Rc::new(self);
        let events = vec![
            CGEventType::MouseMoved,
            CGEventType::LeftMouseDragged,
            CGEventType::RightMouseDragged,
            CGEventType::OtherMouseDragged,
            CGEventType::LeftMouseDown,
            CGEventType::LeftMouseUp,
            CGEventType::RightMouseDown,
            CGEventType::RightMouseUp,
            CGEventType::OtherMouseDown,
            CGEventType::OtherMouseUp,
            CGEventType::ScrollWheel,
            CGEventType::KeyDown,
            CGEventType::KeyUp,
            CGEventType::FlagsChanged,
        ];
        tap.look();
        tap.read_layout();
        let lost = std::rc::Rc::new(Cell::new(false));
        let (seen, seen_lost) = (tap.clone(), lost.clone());
        let on_event = move |_, kind, event: &CGEvent| {
            // Whatever happens in here, macOS gets an answer.
            let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                seen.event(kind, event, &seen_lost)
            }));
            let answer = answer.unwrap_or_else(|_| {
                seen.shared.with(|m| m.give_back(Some("Something went wrong in the app.".into())));
                Verdict::Pass
            });
            match answer {
                Verdict::Pass => CallbackResult::Keep,
                Verdict::Swallow => CallbackResult::Drop,
            }
        };
        // SAFETY: the tap is used only on this thread, and gone before it ends.
        let made = unsafe {
            CGEventTap::new_unchecked(
                CGEventTapLocation::HID,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::Default,
                events,
                on_event,
            )
        };
        let source = made.as_ref().ok().and_then(|m| m.mach_port().create_runloop_source(0).ok());
        let (Ok(made), Some(source)) = (made, source) else {
            let _ = tell.send(None);
            return;
        };
        let run_loop = CFRunLoop::get_current();
        run_loop.add_source(&source, unsafe { kCFRunLoopCommonModes });
        made.enable();
        let _ = tell.send(Some(run_loop));
        while !stop.load(Ordering::Relaxed) {
            let wait = if tap.shared.with(|m| m.busy()) { SOON } else { IDLE };
            CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, Duration::from_secs_f64(wait), false);
            tap.look();
            tap.shared.with(|m| m.tick(Instant::now()));
            tap.follow();
            tap.mark(tap.shared.with(|m| m.strips()));
            if lost.take() {
                made.enable();
            }
        }
        // First the pointer, then the tap.
        tap.shared.with(|m| m.give_back(None));
        tap.follow();
        tap.mark(Strips::default());
    }

    /// What there is to know besides events.
    fn look(&self) {
        let displays = CGDisplay::active_displays().unwrap_or_default();
        let displays = displays.into_iter().map(|id| {
            let b = CGDisplay::new(id).bounds();
            Rect { x: b.origin.x, y: b.origin.y, w: b.size.width, h: b.size.height }
        });
        let displays = displays.collect();
        let kept = unsafe { IsSecureEventInputEnabled() != 0 };
        self.shared.with(|m| {
            m.set_displays(displays);
            m.set_kept(kept);
        });
    }

    fn event(&self, kind: CGEventType, event: &CGEvent, lost: &Cell<bool>) -> Verdict {
        if matches!(kind, CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput) {
            log::warn!("control: macOS turned the tap off");
            self.shared.with(|m| m.tap_lost());
            self.follow();
            // Turned on again by the loop, once the pointer is back.
            lost.set(true);
            CFRunLoop::get_current().stop();
            return Verdict::Pass;
        }
        let Some(what) = happened(kind, event) else { return Verdict::Pass };
        let mut keys = self.keys.borrow_mut();
        keys.caps = event.get_flags().contains(CGEventFlags::CGEventFlagAlphaShift);
        keys.kind = event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYBOARD_TYPE) as u32;
        let verdict = self.shared.with(|m| m.happened(&what, &mut *keys, Instant::now()));
        drop(keys);
        self.follow();
        verdict
    }

    /// Freeze and hide the Mac's pointer, or let it go, as the machine has it.
    fn follow(&self) {
        let (wanted, place) = self.shared.with(|m| (m.grabbed(), m.place()));
        if self.grabbed.replace(wanted) == wanted {
            return;
        }
        let main = CGDisplay::main();
        if wanted {
            self.read_layout();
            hide_in_background();
            let _ = main.hide_cursor();
            let _ = CGDisplay::associate_mouse_and_mouse_cursor_position(false);
        } else {
            if let Some((x, y)) = place {
                let _ = CGDisplay::warp_mouse_cursor_position(CGPoint::new(x, y));
            }
            // After moving it, or macOS ignores the mouse for a quarter of a second.
            let _ = CGDisplay::associate_mouse_and_mouse_cursor_position(true);
            let _ = main.show_cursor();
        }
        self.mark(self.shared.with(|m| m.strips()));
    }

    /// Have these strips on screen.
    fn mark(&self, strips: Strips) {
        if *self.strips.borrow() == strips {
            return;
        }
        self.strips.replace(strips.clone());
        (self.on_main)(Box::new(move || strip::show(&strips)));
    }

    /// Ask for the keyboard layout, which the user may have switched.
    fn read_layout(&self) {
        let layout = self.keys.try_borrow().map(|k| k.layout.clone());
        let Ok(layout) = layout else { return };
        (self.on_main)(Box::new(move || {
            let now = current_layout();
            if !now.is_empty() {
                *layout.write().unwrap_or_else(|e| e.into_inner()) = now;
            }
        }));
    }
}

fn happened(kind: CGEventType, e: &CGEvent) -> Option<Happened> {
    let number = |field| e.get_double_value_field(field) as f32;
    let button = |button, pressed| Happened::Button { button, pressed };
    Some(match kind {
        CGEventType::MouseMoved
        | CGEventType::LeftMouseDragged
        | CGEventType::RightMouseDragged
        | CGEventType::OtherMouseDragged => {
            let at = e.location();
            Happened::Motion {
                at: (at.x, at.y),
                dx: number(EventField::MOUSE_EVENT_DELTA_X),
                dy: number(EventField::MOUSE_EVENT_DELTA_Y),
            }
        }
        CGEventType::LeftMouseDown => button(Some(InputButton::Primary), true),
        CGEventType::LeftMouseUp => button(Some(InputButton::Primary), false),
        CGEventType::RightMouseDown => button(Some(InputButton::Secondary), true),
        CGEventType::RightMouseUp => button(Some(InputButton::Secondary), false),
        CGEventType::OtherMouseDown => button(None, true),
        CGEventType::OtherMouseUp => button(None, false),
        // Up is positive here, and moves content down.
        CGEventType::ScrollWheel => Happened::Scroll {
            dx: -number(EventField::SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_2),
            dy: -number(EventField::SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_1),
        },
        CGEventType::KeyDown | CGEventType::KeyUp => Happened::Key {
            code: e.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE) as u16,
            pressed: matches!(kind, CGEventType::KeyDown),
            repeat: e.get_integer_value_field(EventField::KEYBOARD_EVENT_AUTOREPEAT) != 0,
            mods: mods(e.get_flags()),
        },
        CGEventType::FlagsChanged => Happened::Mods(mods(e.get_flags())),
        _ => return None,
    })
}

/// Each key stays what it is: Command is `logo`, the device's own Command, which is its
/// `Mod` unless the user chose otherwise there (`docs/keymap.md`).
fn mods(f: CGEventFlags) -> InputMods {
    InputMods {
        ctrl: f.contains(CGEventFlags::CGEventFlagControl),
        alt: f.contains(CGEventFlags::CGEventFlagAlternate),
        shift: f.contains(CGEventFlags::CGEventFlagShift),
        logo: f.contains(CGEventFlags::CGEventFlagCommand),
    }
}

/// The keys the device knows by name.
fn by_name(code: u16) -> Option<&'static str> {
    Some(match code {
        KeyCode::RETURN | KeyCode::ANSI_KEYPAD_ENTER => "enter",
        KeyCode::TAB => "tab",
        KeyCode::ESCAPE => "escape",
        KeyCode::DELETE => "backspace",
        KeyCode::FORWARD_DELETE => "delete",
        KeyCode::LEFT_ARROW => "left",
        KeyCode::RIGHT_ARROW => "right",
        KeyCode::UP_ARROW => "up",
        KeyCode::DOWN_ARROW => "down",
        KeyCode::HOME => "home",
        KeyCode::END => "end",
        KeyCode::PAGE_UP => "pageup",
        KeyCode::PAGE_DOWN => "pagedown",
        _ => return None,
    })
}

/// What keys type in the Mac's keyboard layout.
struct Keys {
    layout: Arc<RwLock<Vec<u64>>>,
    caps: bool,
    /// The kind of keyboard, which some layouts depend on.
    kind: u32,
    /// `UCKeyTranslate`'s own: an accent waiting for its letter.
    accent: u32,
}

impl Layout for Keys {
    fn names(&mut self, code: u16, mods: InputMods) -> Vec<String> {
        if let Some(name) = by_name(code) {
            self.accent = 0;
            return vec![name.into()];
        }
        let layout = self.layout.read().unwrap_or_else(|e| e.into_inner());
        if layout.is_empty() {
            return Vec::new();
        }
        // Carbon's bits. Control is left out, as it makes control characters, and so are
        // Shift's signs in a shortcut: the device goes by the key, and told of Shift.
        let shortcut = mods.logo || mods.ctrl;
        let bits = u32::from(mods.logo)
            | u32::from(mods.shift && !shortcut) << 1
            | u32::from(self.caps && !shortcut) << 2
            | u32::from(mods.alt && !shortcut) << 3;
        let (mut out, mut len) = ([0u16; 8], 0);
        const DOWN: u16 = 0;
        let status = unsafe {
            let layout = layout.as_ptr().cast();
            let accent = &raw mut self.accent;
            UCKeyTranslate(layout, code, DOWN, bits, self.kind, 0, accent, 8, &mut len, out.as_mut_ptr())
        };
        if status != 0 {
            return Vec::new();
        }
        let typed = String::from_utf16_lossy(&out[..len.min(8)]);
        typed.chars().filter(|c| is_typed(*c)).map(String::from).collect()
    }

    fn forget(&mut self) {
        self.accent = 0;
    }
}

/// Not a control character, nor one of those Apple uses for function keys.
fn is_typed(c: char) -> bool {
    !c.is_control() && !('\u{f700}'..='\u{f8ff}').contains(&c)
}

/// The layout in use. On the main thread only.
fn current_layout() -> Vec<u64> {
    unsafe {
        let source = TISCopyCurrentKeyboardLayoutInputSource();
        if source.is_null() {
            return Vec::new();
        }
        let data = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData) as CFDataRef;
        let mut words = Vec::new();
        if !data.is_null() {
            let data = CFData::wrap_under_get_rule(data);
            for bytes in data.bytes().chunks(8) {
                let mut word = [0; 8];
                word[..bytes.len()].copy_from_slice(bytes);
                words.push(u64::from_ne_bytes(word));
            }
        }
        core_foundation::base::CFRelease(source);
        words
    }
}

/// Let this app hide the pointer while another is in front, which macOS otherwise ignores.
/// There's no public way, so it's looked up, and done without if it's gone: the pointer
/// then stays in sight at the edge, still frozen.
fn hide_in_background() {
    type Connection = unsafe extern "C" fn() -> i32;
    type Set = unsafe extern "C" fn(i32, i32, CFStringRef, *const c_void) -> i32;
    const RTLD_DEFAULT: *mut c_void = -2isize as *mut c_void;
    let find = |name: &CStr| unsafe { dlsym(RTLD_DEFAULT, name.as_ptr()) };
    let (connection, set) = (find(c"_CGSDefaultConnection"), find(c"CGSSetConnectionProperty"));
    if connection.is_null() || set.is_null() {
        return;
    }
    // SAFETY: these have had these types since Mac OS X 10.
    unsafe {
        let connection = std::mem::transmute::<*mut c_void, Connection>(connection)();
        let set = std::mem::transmute::<*mut c_void, Set>(set);
        let name = CFString::from_static_string("SetsCursorInBackground");
        set(connection, connection, name.as_concrete_TypeRef(), CFBoolean::true_value().as_CFTypeRef());
    }
}

unsafe extern "C" {
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    static kAXTrustedCheckOptionPrompt: CFStringRef;
    fn AXIsProcessTrusted() -> u8;
    fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> u8;
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    static kTISPropertyUnicodeKeyLayoutData: CFStringRef;
    fn IsSecureEventInputEnabled() -> u8;
    fn TISCopyCurrentKeyboardLayoutInputSource() -> *const c_void;
    fn TISGetInputSourceProperty(source: *const c_void, key: CFStringRef) -> *const c_void;
    fn UCKeyTranslate(
        layout: *const c_void,
        code: u16,
        action: u16,
        modifiers: u32,
        keyboard: u32,
        options: u32,
        accent: *mut u32,
        max: usize,
        len: *mut usize,
        out: *mut u16,
    ) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_read_as_the_device_means_them() {
        use core_graphics::event::CGMouseButton;
        use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
        let source = || CGEventSource::new(CGEventSourceStateID::Private).unwrap();
        // Made here and posted nowhere.
        let e = CGEvent::new_keyboard_event(source(), KeyCode::ANSI_Q, true).unwrap();
        e.set_flags(CGEventFlags::CGEventFlagCommand | CGEventFlags::CGEventFlagShift);
        let held = InputMods { logo: true, shift: true, ..Default::default() };
        assert_eq!(
            happened(CGEventType::KeyDown, &e),
            Some(Happened::Key { code: KeyCode::ANSI_Q, pressed: true, repeat: false, mods: held })
        );
        assert_eq!(happened(CGEventType::FlagsChanged, &e), Some(Happened::Mods(held)));
        let (dragged, left) = (CGEventType::LeftMouseDragged, CGMouseButton::Left);
        let e = CGEvent::new_mouse_event(source(), dragged, CGPoint::new(10.0, 20.0), left).unwrap();
        e.set_integer_value_field(EventField::MOUSE_EVENT_DELTA_X, -3);
        e.set_integer_value_field(EventField::MOUSE_EVENT_DELTA_Y, 4);
        assert_eq!(
            happened(CGEventType::LeftMouseDragged, &e),
            Some(Happened::Motion { at: (10.0, 20.0), dx: -3.0, dy: 4.0 })
        );
    }

    /// macOS tells the layout on the main thread only, where this must run:
    /// `cargo test --lib typed_in_this_layout -- --ignored --test-threads=1`.
    #[test]
    #[ignore = "needs the main thread and a US keyboard layout"]
    fn typed_in_this_layout() {
        let layout = Arc::new(RwLock::new(current_layout()));
        let mut keys = Keys { layout, caps: false, kind: 0, accent: 0 };
        let none = InputMods::default();
        let (shift, alt) = (InputMods { shift: true, ..none }, InputMods { alt: true, ..none });
        let mut typed = |code, mods| keys.names(code, mods).concat();
        assert_eq!(typed(KeyCode::ANSI_Q, none), "q");
        assert_eq!(typed(KeyCode::ANSI_Q, shift), "Q");
        assert_eq!(typed(KeyCode::ANSI_SLASH, shift), "?");
        assert_eq!(typed(KeyCode::ANSI_KEYPAD_7, none), "7");
        assert_eq!(typed(KeyCode::ANSI_P, alt), "π");
        // Shortcuts are sent as the key.
        assert_eq!(typed(KeyCode::ANSI_Z, InputMods { logo: true, ..shift }), "z");
        assert_eq!(typed(KeyCode::ANSI_C, InputMods { ctrl: true, ..none }), "c");
        assert_eq!(typed(KeyCode::ANSI_P, InputMods { logo: true, ..alt }), "p");
        // An accent waits for its letter.
        assert_eq!(typed(KeyCode::ANSI_E, alt), "");
        assert_eq!(typed(KeyCode::ANSI_E, none), "é");
        assert_eq!(typed(KeyCode::ANSI_E, alt), "");
        assert_eq!(typed(KeyCode::SPACE, none), "´");
        assert_eq!(typed(KeyCode::SPACE, none), " ");
        assert_eq!(typed(KeyCode::ANSI_E, none), "e");
        assert_eq!(typed(KeyCode::F5, none), "");
    }

    #[test]
    fn keys_the_device_names_need_no_layout() {
        let mut keys = Keys { layout: Arc::default(), caps: false, kind: 0, accent: 0 };
        assert_eq!(keys.names(KeyCode::RETURN, InputMods::default()), ["enter"]);
        assert_eq!(keys.names(KeyCode::DELETE, InputMods::default()), ["backspace"]);
        assert!(keys.names(KeyCode::ANSI_A, InputMods::default()).is_empty());
        assert!(is_typed('é') && !is_typed('\u{10}') && !is_typed('\u{f704}'));
    }
}
