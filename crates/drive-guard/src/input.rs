//! The kernel's input events (`/dev/input/event*`), as what the message needs: where the
//! pointer is, and presses. The compositor's libinput can't be used: it reads files.

use std::time::{Duration, Instant};

/// An event's size on a 64-bit machine: a time of 16 bytes, type, code and value.
pub const SIZE: usize = 24;

const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const EV_ABS: u16 = 3;
const X: u16 = 0;
const Y: u16 = 1;
const BTN_LEFT: u16 = 0x110;
const BTN_TOUCH: u16 = 0x14a;
/// Enter, the number pad's Enter, Space and the power button.
const PRESSES: [u16; 4] = [28, 96, 57, 116];

/// A touch this short, which hardly moves, is a click.
const TAP: Duration = Duration::from_millis(250);

/// How a device points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// Keys and mice.
    Relative,
    /// Fingers on it move the pointer. The lowest and highest x, and y.
    Touchpad([(i32, i32); 2]),
    /// It says where on the screen: a tablet, a touchscreen, an emulator's mouse.
    Absolute([(i32, i32); 2]),
}

/// What a device's events come to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Did {
    /// The pointer moves by this much of the screen's width, both ways.
    By(f32, f32),
    /// It moves to this place, each from 0 to 1.
    To(Option<f32>, Option<f32>),
    Down,
    Up,
    /// A key that stands for the button.
    Press,
}

pub struct Device {
    kind: Kind,
    /// Where the finger was last, by axis.
    last: [Option<i32>; 2],
    touched: Option<Instant>,
    moved: f32,
}

impl Device {
    pub fn new(kind: Kind) -> Device {
        Device { kind, last: [None; 2], touched: None, moved: 0.0 }
    }

    /// What the event `bytes` does, read at `now`.
    pub fn event(&mut self, bytes: &[u8; SIZE], now: Instant) -> Vec<Did> {
        let short = |i| u16::from_ne_bytes([bytes[i], bytes[i + 1]]);
        let value = i32::from_ne_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        match (short(16), short(18), value) {
            (EV_KEY, code, 1) if PRESSES.contains(&code) => vec![Did::Press],
            (EV_KEY, BTN_LEFT, 1) => vec![Did::Down],
            (EV_KEY, BTN_LEFT, 0) => vec![Did::Up],
            (EV_KEY, BTN_TOUCH, v) => self.touch(v != 0, now),
            // Counts of a mouse, about one to a pixel of a small screen.
            (EV_REL, X, v) => vec![Did::By(v as f32 / 1000.0, 0.0)],
            (EV_REL, Y, v) => vec![Did::By(0.0, v as f32 / 1000.0)],
            (EV_ABS, axis @ (X | Y), v) => self.at(axis as usize, v).into_iter().collect(),
            _ => Vec::new(),
        }
    }

    fn touch(&mut self, down: bool, now: Instant) -> Vec<Did> {
        self.last = [None; 2];
        let began = std::mem::replace(&mut self.touched, down.then_some(now));
        let moved = std::mem::take(&mut self.moved);
        match self.kind {
            Kind::Absolute(_) => vec![if down { Did::Down } else { Did::Up }],
            Kind::Touchpad(_) if !down && moved < 0.02 && began.is_some_and(|t| now - t < TAP) => {
                vec![Did::Down, Did::Up]
            }
            _ => Vec::new(),
        }
    }

    fn at(&mut self, axis: usize, v: i32) -> Option<Did> {
        match self.kind {
            Kind::Relative => None,
            Kind::Absolute(ranges) => {
                let (low, high) = ranges[axis];
                let at = Some(((v - low) as f32 / (high - low).max(1) as f32).clamp(0.0, 1.0));
                Some(if axis == 0 { Did::To(at, None) } else { Did::To(None, at) })
            }
            Kind::Touchpad(ranges) => {
                // By the width both ways, or up and down would be faster.
                let wide = (ranges[0].1 - ranges[0].0).max(1) as f32;
                let by = (v - self.last[axis].replace(v)?) as f32 / wide;
                // Another finger took over.
                if by.abs() > 0.2 {
                    return None;
                }
                self.moved += by.abs();
                Some(if axis == 0 { Did::By(by, 0.0) } else { Did::By(0.0, by) })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: u16, code: u16, value: i32) -> [u8; SIZE] {
        let mut e = [0; SIZE];
        e[16..18].copy_from_slice(&kind.to_ne_bytes());
        e[18..20].copy_from_slice(&code.to_ne_bytes());
        e[20..].copy_from_slice(&value.to_ne_bytes());
        e
    }

    fn all(d: &mut Device, now: Instant, events: &[(u16, u16, i32)]) -> Vec<Did> {
        events.iter().flat_map(|&(k, c, v)| d.event(&event(k, c, v), now)).collect()
    }

    #[test]
    fn keys_press_once_however_long_theyre_held() {
        let mut d = Device::new(Kind::Relative);
        for key in PRESSES {
            let held = [(EV_KEY, key, 1), (EV_KEY, key, 2), (EV_KEY, key, 0)];
            assert_eq!(all(&mut d, Instant::now(), &held), [Did::Press]);
        }
        assert_eq!(all(&mut d, Instant::now(), &[(EV_KEY, 30, 1), (0, 0, 0)]), []);
    }

    #[test]
    fn a_mouse_moves_by_and_a_tablet_to() {
        let now = Instant::now();
        let mut mouse = Device::new(Kind::Relative);
        assert_eq!(all(&mut mouse, now, &[(EV_REL, X, 10)]), [Did::By(0.01, 0.0)]);
        assert_eq!(
            all(&mut mouse, now, &[(EV_KEY, BTN_LEFT, 1), (EV_KEY, BTN_LEFT, 0)]),
            [Did::Down, Did::Up]
        );
        let mut tablet = Device::new(Kind::Absolute([(0, 100), (0, 200)]));
        assert_eq!(
            all(&mut tablet, now, &[(EV_ABS, X, 50), (EV_ABS, Y, 50)]),
            [Did::To(Some(0.5), None), Did::To(None, Some(0.25))]
        );
    }

    #[test]
    fn a_finger_moves_the_pointer_and_a_tap_clicks() {
        let start = Instant::now();
        let mut pad = Device::new(Kind::Touchpad([(0, 1000), (0, 500)]));
        let down = [(EV_KEY, BTN_TOUCH, 1), (EV_ABS, X, 400), (EV_ABS, Y, 400)];
        assert_eq!(all(&mut pad, start, &down), [], "putting a finger down moves nothing");
        assert_eq!(all(&mut pad, start, &[(EV_KEY, BTN_TOUCH, 0)]), [Did::Down, Did::Up]);
        all(&mut pad, start, &down);
        assert_eq!(all(&mut pad, start, &[(EV_ABS, X, 500), (EV_ABS, X, 900)]), [Did::By(0.1, 0.0)]);
        assert_eq!(all(&mut pad, start, &[(EV_KEY, BTN_TOUCH, 0)]), [], "a move isn't a tap");
        all(&mut pad, start, &down);
        assert_eq!(all(&mut pad, start + TAP, &[(EV_KEY, BTN_TOUCH, 0)]), [], "nor a finger that rests");
    }
}
