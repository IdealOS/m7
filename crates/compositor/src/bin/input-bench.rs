//! Moves a virtual pointer on a Linux device, for `tools/pi-latency` to time what the
//! desktop does with it: the events go through the kernel and libinput as a mouse's do.
//!
//! `input-bench WxH STEP...`, with the screen's size in pixels, runs the steps in turn:
//!
//! - `drag:X0,Y0,X1,Y1,MS`: press at the first point, go to the second and back in MS
//!   milliseconds, a move every 8 ms, and let go.
//! - `scroll:X,Y,N,PAUSE_MS`: N wheel steps at a point, PAUSE_MS apart, ten down then
//!   ten up. Each is marked `input-bench: scroll` in the kernel's trace
//!   (`trace_marker`), if that's there, just before it's sent.
//! - `wait:MS`
//!
//! It makes the device through `/dev/uinput`, so it needs root and that module, and the
//! device goes when it ends. The compositor times drags itself (the log's `drag (move)`).

#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let usage = "usage: input-bench WxH (drag:X0,Y0,X1,Y1,MS | scroll:X,Y,N,PAUSE_MS | wait:MS)...";
    let size = args.next().ok_or(usage)?;
    let (w, h) = size.split_once('x').ok_or(usage)?;
    // All read before anything moves.
    let steps =
        args.map(|a| Step::parse(&a).ok_or(format!("{a}: {usage}"))).collect::<Result<Vec<_>, _>>()?;
    let mut pointer = device::Pointer::new(w.parse()?, h.parse()?)?;
    for step in steps {
        pointer.run(&step)?;
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn main() {
    // Only for `cargo clippy` and the tests to see the steps' parsing elsewhere.
    let steps: Vec<_> = std::env::args().skip(2).map(|a| Step::parse(&a)).collect();
    eprintln!("input-bench: needs Linux's /dev/uinput; {} steps not run: {steps:?}", steps.len());
}

/// One thing to do with the pointer; see the top of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Drag { from: (i32, i32), to: (i32, i32), ms: u32 },
    Scroll { at: (i32, i32), steps: u32, pause_ms: u32 },
    Wait { ms: u32 },
}

impl Step {
    fn parse(arg: &str) -> Option<Step> {
        let (what, numbers) = arg.split_once(':')?;
        let n: Vec<i32> = numbers.split(',').map(|n| n.parse().ok()).collect::<Option<_>>()?;
        let count = |n: i32| u32::try_from(n).ok();
        Some(match (what, n.as_slice()) {
            ("drag", &[x0, y0, x1, y1, ms]) => Step::Drag { from: (x0, y0), to: (x1, y1), ms: count(ms)? },
            ("scroll", &[x, y, steps, pause]) => {
                Step::Scroll { at: (x, y), steps: count(steps)?, pause_ms: count(pause)? }
            }
            ("wait", &[ms]) => Step::Wait { ms: count(ms)? },
            _ => return None,
        })
    }
}

/// Where a drag is `t` (0 to 1) of the way through: there and back, slowing to turn.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn there_and_back(from: (i32, i32), to: (i32, i32), t: f64) -> (i32, i32) {
    let part = (1.0 - (t * std::f64::consts::TAU).cos()) / 2.0;
    let along = |a: i32, b: i32| a + (f64::from(b - a) * part).round() as i32;
    (along(from.0, to.0), along(from.1, to.1))
}

#[cfg(target_os = "linux")]
mod device {
    use std::fs::{File, OpenOptions};
    use std::io::{self, Write};
    use std::os::fd::AsRawFd;
    use std::thread::sleep;
    use std::time::{Duration, Instant};

    use super::{Step, there_and_back};

    // linux/uinput.h and linux/input-event-codes.h.
    const UI_DEV_CREATE: libc::c_ulong = 0x5501;
    const UI_DEV_DESTROY: libc::c_ulong = 0x5502;
    const UI_SET_EVBIT: libc::c_ulong = 0x4004_5564;
    const UI_SET_KEYBIT: libc::c_ulong = 0x4004_5565;
    const UI_SET_RELBIT: libc::c_ulong = 0x4004_5566;
    const UI_SET_ABSBIT: libc::c_ulong = 0x4004_5567;
    const EV_SYN: u16 = 0;
    const EV_KEY: u16 = 1;
    const EV_REL: u16 = 2;
    const EV_ABS: u16 = 3;
    const REL_WHEEL: u16 = 8;
    const BTN_LEFT: u16 = 0x110;
    const ABS_X: u16 = 0;
    const ABS_Y: u16 = 1;

    /// How often a mouse reports, about.
    const EVERY: Duration = Duration::from_millis(8);
    /// Wheel steps one way before turning back.
    const TURN: u32 = 10;

    pub struct Pointer {
        dev: File,
        /// The kernel's trace, to say when each wheel step was sent.
        marker: Option<File>,
    }

    impl Pointer {
        /// A pointer that says where it is on a screen `w` by `h`, so no acceleration
        /// moves it elsewhere. Waits for the compositor to find it.
        pub fn new(w: i32, h: i32) -> io::Result<Pointer> {
            let dev = OpenOptions::new().write(true).open("/dev/uinput")?;
            let bits = [
                (UI_SET_EVBIT, EV_KEY),
                (UI_SET_EVBIT, EV_REL),
                (UI_SET_EVBIT, EV_ABS),
                (UI_SET_KEYBIT, BTN_LEFT),
                (UI_SET_RELBIT, REL_WHEEL),
                (UI_SET_ABSBIT, ABS_X),
                (UI_SET_ABSBIT, ABS_Y),
            ];
            for (request, bit) in bits {
                call(&dev, request, bit.into())?;
            }
            // struct uinput_user_dev: the name (80 bytes), bus, vendor, product and
            // version (u16), ff_effects_max (u32), then absmax, absmin, absfuzz and
            // absflat, 64 i32 each.
            let mut setup = vec![0u8; 80 + 8 + 4 + 4 * 64 * 4];
            setup[..11].copy_from_slice(b"input-bench");
            for (at, value) in [(80, 6u16), (82, 1), (84, 1)] {
                setup[at..at + 2].copy_from_slice(&value.to_ne_bytes());
            }
            for (axis, most) in [(0, w), (1, h)] {
                let at = 92 + axis * 4;
                setup[at..at + 4].copy_from_slice(&(most - 1).to_ne_bytes());
            }
            (&dev).write_all(&setup)?;
            call(&dev, UI_DEV_CREATE, 0)?;
            let marker = OpenOptions::new().write(true).open("/sys/kernel/tracing/trace_marker").ok();
            sleep(Duration::from_secs(2));
            Ok(Pointer { dev, marker })
        }

        pub fn run(&mut self, step: &Step) -> io::Result<()> {
            match *step {
                Step::Wait { ms } => sleep(Duration::from_millis(ms.into())),
                Step::Drag { from, to, ms } => {
                    self.go(from)?;
                    sleep(Duration::from_millis(300));
                    self.send(&[(EV_KEY, BTN_LEFT, 1)])?;
                    let (started, whole) = (Instant::now(), Duration::from_millis(ms.into()));
                    while started.elapsed() < whole {
                        sleep(EVERY);
                        let t = started.elapsed().as_secs_f64() / whole.as_secs_f64();
                        self.go(there_and_back(from, to, t.min(1.0)))?;
                    }
                    self.send(&[(EV_KEY, BTN_LEFT, 0)])?;
                }
                Step::Scroll { at, steps, pause_ms } => {
                    self.go(at)?;
                    for i in 0..steps {
                        sleep(Duration::from_millis(pause_ms.into()));
                        if let Some(m) = &mut self.marker {
                            m.write_all(b"input-bench: scroll\n")?;
                        }
                        let down = (i / TURN).is_multiple_of(2);
                        self.send(&[(EV_REL, REL_WHEEL, if down { -1 } else { 1 })])?;
                    }
                }
            }
            Ok(())
        }

        fn go(&mut self, (x, y): (i32, i32)) -> io::Result<()> {
            self.send(&[(EV_ABS, ABS_X, x), (EV_ABS, ABS_Y, y)])
        }

        /// Events that happened together: struct input_event each, stamped by the
        /// kernel, then the report that ends them.
        fn send(&mut self, events: &[(u16, u16, i32)]) -> io::Result<()> {
            let mut bytes = Vec::new();
            for (kind, code, value) in events.iter().chain(&[(EV_SYN, 0, 0)]) {
                bytes.extend([0u8; size_of::<libc::timeval>()]);
                bytes.extend(kind.to_ne_bytes());
                bytes.extend(code.to_ne_bytes());
                bytes.extend(value.to_ne_bytes());
            }
            self.dev.write_all(&bytes)
        }
    }

    impl Drop for Pointer {
        fn drop(&mut self) {
            let _ = call(&self.dev, UI_DEV_DESTROY, 0);
        }
    }

    fn call(dev: &File, request: libc::c_ulong, value: libc::c_ulong) -> io::Result<()> {
        // SAFETY: these uinput requests take a number, not a pointer.
        let done = unsafe { libc::ioctl(dev.as_raw_fd(), request as _, value) };
        if done < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_parse() {
        assert_eq!(
            Step::parse("drag:10,20,300,40,1500"),
            Some(Step::Drag { from: (10, 20), to: (300, 40), ms: 1500 })
        );
        assert_eq!(
            Step::parse("scroll:5,6,15,1000"),
            Some(Step::Scroll { at: (5, 6), steps: 15, pause_ms: 1000 })
        );
        assert_eq!(Step::parse("wait:250"), Some(Step::Wait { ms: 250 }));
        for bad in ["wait", "wait:", "wait:-1", "wait:1,2", "drag:1,2,3,4", "jump:1"] {
            assert_eq!(Step::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_drag_ends_where_it_began() {
        let (from, to) = ((100, 100), (400, 200));
        assert_eq!(there_and_back(from, to, 0.0), from);
        assert_eq!(there_and_back(from, to, 0.5), to);
        assert_eq!(there_and_back(from, to, 1.0), from);
    }
}
