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
}

#[cfg(test)]
mod tests {
    use super::*;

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
