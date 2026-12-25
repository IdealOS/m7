//! Keeping the hardware cursor in step with what it drags.
//!
//! The KMS backend draws the pointer on the display's cursor plane, so it could move
//! the moment input arrives. Whatever the pointer drags (a window, a resize edge, a
//! slider) moves only when a frame is drawn and flipped, a refresh or two later. If the
//! cursor moved at input time, the grab point would slide away from it during every
//! drag and catch up when it stopped: the window "swims" behind the pointer.
//!
//! So while the pointer holds something, the cursor moves once a frame instead: after
//! the frame step, to where the pointer was when that frame was drawn. A frame drawn
//! there was just queued for the next vblank, and a cursor move also lands at the next
//! vblank, so the two appear together. Input isn't read between drawing a frame and
//! queueing it, so "where the pointer is now" is the position the frame was drawn
//! from. With nothing held, the cursor follows input at once, as before.
//!
//! The cost: during a drag the cursor moves at the frame rate, not the input rate, and
//! it's as late as the window is. It's never later than what it drags, which is what
//! the eye tracks.

//!
//! With nothing held, "at once" can't mean "once the frame loop gets to it": that
//! waits for the GPU, lays out, and works out what's under the pointer, which takes
//! longer over some apps than others and longer still on a busy machine. So the thread
//! that reads the mouse moves the cursor itself, ahead of the loop ([`Lead`]).

use crate::input::{Input, moved};

/// Whether the thread that reads the mouse moves the cursor, or the frame loop does,
/// and where it is.
///
/// The reader leads until a button is pressed: what's pressed may be dragged, and only
/// the loop knows. It has the lead back once the loop has handled what was read and
/// holds nothing.
#[derive(Debug)]
pub struct Lead {
    bounds: (f32, f32),
    /// Where the cursor is on screen.
    shown: (f32, f32),
    leading: bool,
}

impl Lead {
    pub fn new(at: (f32, f32), bounds: (f32, f32)) -> Lead {
        Lead { bounds, shown: at, leading: true }
    }

    /// Where the cursor is on screen.
    pub fn shown(&self) -> (f32, f32) {
        self.shown
    }

    /// The reader read `inputs`. Returns where to put the cursor now, if it's to move.
    pub fn read(&mut self, inputs: &[Input]) -> Option<(f32, f32)> {
        self.advance(self.shown, inputs)
    }

    /// The loop put the cursor at `at`, with the frame that shows what it drags.
    pub fn put(&mut self, at: (f32, f32)) {
        self.shown = at;
    }

    /// The loop has the pointer at `at`, with `unread` still to handle. If it's `free`
    /// (nothing held, and no frame the cursor waits for), the reader leads from there.
    /// Returns where to put the cursor, if that isn't where it is.
    pub fn hand_over(&mut self, at: (f32, f32), free: bool, unread: &[Input]) -> Option<(f32, f32)> {
        self.leading = free;
        if free { self.advance(at, unread) } else { None }
    }

    fn advance(&mut self, mut at: (f32, f32), inputs: &[Input]) -> Option<(f32, f32)> {
        if !self.leading {
            return None;
        }
        for input in inputs {
            if matches!(input, Input::Button { pressed: true } | Input::Secondary { pressed: true }) {
                self.leading = false;
                break;
            }
            at = moved(at, input, self.bounds).unwrap_or(at);
        }
        (std::mem::replace(&mut self.shown, at) != at).then_some(at)
    }
}

/// Decides when to move the hardware cursor. See the module docs.
#[derive(Debug)]
pub struct CursorFollow {
    /// Hold the cursor back during drags at all (`--cursor-sync off` turns it off, to
    /// compare).
    sync: bool,
    /// The pointer moved since the cursor last did.
    behind: bool,
}

impl CursorFollow {
    pub fn new(sync: bool) -> CursorFollow {
        CursorFollow { sync, behind: false }
    }

    /// After one input: `moved` says it moved the pointer, `holding` that the desktop
    /// now holds something with it. Returns whether to move the cursor right away.
    pub fn input(&mut self, moved: bool, holding: bool) -> bool {
        // Once behind, stay behind until a frame step catches up, even if the button
        // just came up: the frame showing the last move hasn't been drawn yet.
        if (self.sync && holding) || self.behind {
            self.behind |= moved;
            false
        } else {
            moved
        }
    }

    /// After the frame step: a frame was drawn and queued, or there was nothing new to
    /// draw. Returns whether to move the cursor now, to where the pointer is.
    pub fn frame(&mut self) -> bool {
        std::mem::take(&mut self.behind)
    }

    /// Whether the cursor waits for a frame, so nothing else may move it: something is
    /// dragged (`holding`), or was until just now.
    pub fn waits(&self, holding: bool) -> bool {
        self.behind || (self.sync && holding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRESS: Input = Input::Button { pressed: true };

    fn by(dx: f32, dy: f32) -> Input {
        Input::Motion { dx, dy }
    }

    #[test]
    fn the_reader_moves_the_cursor_ahead_of_the_loop() {
        let mut l = Lead::new((50.0, 50.0), (100.0, 100.0));
        assert_eq!(l.read(&[by(5.0, 0.0), by(5.0, 1.0)]), Some((60.0, 51.0)));
        assert_eq!(
            l.read(&[by(500.0, 0.0), by(-9.0, 0.0)]),
            Some((90.0, 51.0)),
            "kept on screen at each step"
        );
        // The loop has only got to the first two, and the cursor doesn't go back.
        assert_eq!(l.hand_over((60.0, 51.0), true, &[by(500.0, 0.0), by(-9.0, 0.0)]), None);
        assert_eq!(l.hand_over((90.0, 51.0), true, &[]), None);
        assert_eq!(l.read(&[Input::Scroll { dx: 0.0, dy: 9.0 }]), None);
        // Another computer moved the pointer meanwhile, and the mouse a little since.
        assert_eq!(l.hand_over((10.0, 10.0), true, &[by(1.0, 1.0)]), Some((11.0, 11.0)));
    }

    #[test]
    fn a_press_leaves_the_cursor_to_the_loop_until_nothing_is_held() {
        let mut l = Lead::new((50.0, 50.0), (100.0, 100.0));
        assert_eq!(l.read(&[by(1.0, 0.0), PRESS, by(9.0, 0.0)]), Some((51.0, 50.0)), "up to the press");
        assert_eq!(l.read(&[by(9.0, 0.0)]), None);
        // It turned out to be a drag, which moves the cursor with its frames.
        assert_eq!(l.hand_over((69.0, 50.0), false, &[]), None);
        l.put((69.0, 50.0));
        assert_eq!(l.read(&[by(1.0, 0.0)]), None);
        assert_eq!(l.hand_over((70.0, 50.0), true, &[]), Some((70.0, 50.0)));
        assert_eq!(l.read(&[by(1.0, 0.0)]), Some((71.0, 50.0)));
        // A press the loop hasn't got to yet keeps the lead from the reader.
        assert_eq!(l.hand_over((71.0, 50.0), true, &[PRESS, by(5.0, 0.0)]), None);
        assert_eq!(l.read(&[by(1.0, 0.0)]), None);
    }

    #[test]
    fn with_nothing_held_the_cursor_follows_input_at_once() {
        let mut f = CursorFollow::new(true);
        assert!(f.input(true, false));
        assert!(!f.input(false, false), "a key press doesn't move it");
        assert!(!f.frame(), "and frames have nothing to catch up");
    }

    #[test]
    fn during_a_drag_the_cursor_moves_once_a_frame() {
        let mut f = CursorFollow::new(true);
        assert!(!f.input(false, true), "the press itself");
        // Several moves arrive before the next frame: the cursor waits for it.
        assert!(!f.input(true, true));
        assert!(!f.input(true, true));
        assert!(f.frame(), "the frame step moves it, once");
        assert!(!f.frame(), "and a frame with no new moves doesn't");
        assert!(!f.input(true, true));
        assert!(f.frame());
    }

    #[test]
    fn letting_go_waits_for_the_frame_that_shows_the_last_move() {
        let mut f = CursorFollow::new(true);
        f.input(false, true);
        f.input(true, true);
        // The button comes up before the last move has been drawn.
        assert!(!f.input(false, false));
        assert!(f.frame(), "the next frame step catches up");
        // Back to following input.
        assert!(f.input(true, false));
    }

    #[test]
    fn with_sync_off_the_cursor_always_follows_input() {
        let mut f = CursorFollow::new(false);
        assert!(f.input(true, true));
        assert!(!f.frame());
    }
}
