//! The strip along the edge of the Mac's screen that leads to the device: faint while
//! the pointer may go there, and bright while it's gone. A window for each stretch of
//! edge, above everything, full-screen apps included, that the mouse goes through.

use std::cell::RefCell;

use core_graphics::display::CGDisplay;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSPanel, NSStatusWindowLevel, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};

use super::machine::{Rect, Strips};

/// How much shows through while the pointer's here.
const FAINT: f64 = 0.45;

thread_local! {
    /// The windows on screen now, on the main thread.
    static SHOWN: RefCell<Vec<Retained<NSPanel>>> = const { RefCell::new(Vec::new()) };
}

/// Show `strips` in place of those before. On the main thread only.
pub fn show(strips: &Strips) {
    let Some(main) = MainThreadMarker::new() else { return };
    // Where macOS's windows count up from: the bottom of the display with the menu bar.
    let bottom = CGDisplay::main().bounds().size.height;
    let new = strips.at.iter().map(|r| window(main, *r, bottom, strips.away)).collect();
    for old in SHOWN.replace(new) {
        old.orderOut(None);
    }
}

fn window(main: MainThreadMarker, r: Rect, bottom: f64, away: bool) -> Retained<NSPanel> {
    let frame = NSRect::new(NSPoint::new(r.x, bottom - r.y - r.h), NSSize::new(r.w, r.h));
    // A panel that never activates its app: macOS shows no other kind of window from an app
    // with a Dock icon over another app's full screen.
    // SAFETY: a plain panel, made on the main thread, that's released only by us.
    let w = unsafe {
        let w = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(main),
            frame,
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        w.setReleasedWhenClosed(false);
        w
    };
    w.setBackgroundColor(Some(&NSColor::controlAccentColor()));
    w.setAlphaValue(if away { 1.0 } else { FAINT });
    w.setHasShadow(false);
    // Panels go away while their app isn't in front, unless told not to.
    w.setHidesOnDeactivate(false);
    w.setIgnoresMouseEvents(true);
    w.setLevel(NSStatusWindowLevel);
    // On every space, those of full-screen apps too: the pointer goes over from there as well.
    w.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    w.orderFrontRegardless();
    w
}
