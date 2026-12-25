//! The thread that reads the mouse and keyboard, and moves the cursor.
//!
//! The frame loop has work that takes as long as it takes: waiting for the GPU, laying
//! out an app, finding what's under the pointer in it. The cursor waited for all of it
//! when the loop moved it, so a heavy app, or a busy machine, was felt in the mouse.
//! This thread waits for nothing but the devices. It puts the cursor where the mouse
//! took it, leaves the inputs for the loop, and wakes it.
//!
//! It runs real-time, so it has a core as soon as the mouse moves, whatever else wants
//! one (a page loading in Servo has a busy thread for each). It takes a sliver of one:
//! a few hundred short wakes a second at most.
//!
//! What's dragged and the cursor move together, with the loop's frames, so then the
//! cursor is the loop's ([`crate::follow`]).

use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;

use super::display::{CursorMover, Display};
use super::input::Devices;
use crate::cursor::Bitmap;
use crate::follow::Lead;
use crate::input::Input;
use crate::stats::PointerLag;

/// This thread's real-time priority: below the sound output's (70), above the kernel's
/// interrupt threads (50), which are done with the mouse once it's readable.
const PRIORITY: libc::c_int = 60;

struct State {
    /// None if they couldn't be opened: another computer may still move the pointer.
    devices: Option<Devices>,
    /// Read, and not yet handled by the loop.
    unread: Vec<Input>,
    lead: Lead,
    mover: CursorMover,
    /// The display is off, where the cursor can't be moved.
    off: bool,
    lag: PointerLag,
    /// Reading the devices failed, which ends the loop.
    failed: Option<String>,
    /// A cursor that didn't move has been logged.
    stuck: bool,
}

// SAFETY: libinput's and xkbcommon's objects may be used from any thread, though only
// by one at a time. All that refer to one another are in here, behind the mutex.
unsafe impl Send for State {}

impl State {
    fn move_to(&mut self, to: Option<(f32, f32)>) {
        let Some(to) = to.filter(|_| !self.off) else { return };
        if let Err(e) = self.mover.move_to(to)
            && !std::mem::replace(&mut self.stuck, true)
        {
            log::warn!("kms: {e}");
        }
    }
}

pub struct Reader {
    state: Arc<Mutex<State>>,
    /// Readable when there's something unread.
    ready: UnixStream,
    /// Closing it ends the thread.
    stop: Option<UnixStream>,
    thread: Option<JoinHandle<()>>,
}

fn locked(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

impl Reader {
    /// Read `devices` from now on, with the pointer at `at`.
    pub fn start(devices: Option<Devices>, display: &Display, at: (f32, f32)) -> Result<Reader, String> {
        let screen = display.size();
        let pair = || {
            let (a, b) = UnixStream::pair()?;
            a.set_nonblocking(true)?;
            b.set_nonblocking(true)?;
            Ok::<_, std::io::Error>((a, b))
        };
        let (ready, tell) = pair().map_err(|e| format!("input: {e}"))?;
        let (stop, stopped) = pair().map_err(|e| format!("input: {e}"))?;
        let any = devices.is_some();
        let state = Arc::new(Mutex::new(State {
            devices,
            unread: Vec::new(),
            lead: Lead::new(at, (screen.0 as f32, screen.1 as f32)),
            mover: display.cursor_mover()?,
            off: false,
            lag: PointerLag::default(),
            failed: None,
            stuck: false,
        }));
        let shared = state.clone();
        let thread = any.then(|| {
            std::thread::Builder::new()
                .name("input".into())
                .spawn(move || run(&shared, screen, &tell, &stopped))
        });
        let thread = thread.transpose().map_err(|e| format!("input: {e}"))?;
        Ok(Reader { state, ready, stop: Some(stop), thread })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.ready.as_fd()
    }

    /// Use the devices, for a moment: the cursor waits meanwhile.
    pub fn with<T>(&self, f: impl FnOnce(&mut Devices) -> T) -> Option<T> {
        locked(&self.state).devices.as_mut().map(f)
    }

    /// Append what was read to `out`.
    pub fn take(&mut self, out: &mut Vec<Input>) -> Result<(), String> {
        let mut sink = [0u8; 256];
        while matches!(self.ready.read(&mut sink), Ok(n) if n > 0) {}
        let mut s = locked(&self.state);
        out.append(&mut s.unread);
        s.failed.take().map_or(Ok(()), Err)
    }

    /// Where the cursor is on screen.
    pub fn shown(&self) -> (f32, f32) {
        locked(&self.state).lead.shown()
    }

    /// Put the cursor at `at`, with the frame that shows what it drags.
    pub fn put(&self, at: (f32, f32)) {
        let mut s = locked(&self.state);
        s.lead.put(at);
        s.move_to(Some(at));
    }

    /// The loop has the pointer at `at`: see [`Lead::hand_over`].
    pub fn hand_over(&self, at: (f32, f32), free: bool) {
        let mut guard = locked(&self.state);
        let s = &mut *guard;
        let to = s.lead.hand_over(at, free, &s.unread);
        s.move_to(to);
    }

    /// Show `image` as the cursor, where it is now.
    pub fn show(&self, display: &mut Display, image: &Bitmap) -> Result<(), String> {
        let mut s = locked(&self.state);
        display.show_cursor(image)?;
        s.mover.hotspot = Some((image.hotspot.0 as i32, image.hotspot.1 as i32));
        let at = s.lead.shown();
        s.move_to(Some(at));
        Ok(())
    }

    /// The display went off, or is on again.
    pub fn set_off(&self, off: bool) {
        let mut s = locked(&self.state);
        s.off = off;
        let at = s.lead.shown();
        s.move_to(Some(at));
    }

    /// How far the cursor trailed the mouse since last asked.
    pub fn take_lag(&self) -> Option<(String, bool)> {
        locked(&self.state).lag.take()
    }

    /// The loop has handled what was read: count how far behind that left a cursor this
    /// thread hadn't moved, unless something's `dragged`, which is timed with its frames.
    pub fn handled(&self, dragged: bool) {
        let mut guard = locked(&self.state);
        let s = &mut *guard;
        if s.unread.is_empty()
            && let Some(behind) = s.devices.as_mut().and_then(Devices::take_moved)
            && !dragged
        {
            s.lag.record(behind);
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.stop = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn run(state: &Mutex<State>, screen: (u32, u32), mut tell: &UnixStream, stopped: &UnixStream) {
    match real_time() {
        Ok(()) => log::info!("input: the cursor has a thread of its own, real-time (SCHED_FIFO {PRIORITY})"),
        Err(e) => log::info!("input: the cursor's thread has the usual priority ({e})"),
    }
    let Some(fd) = locked(state).devices.as_ref().map(|d| d.fd().as_raw_fd()) else { return };
    let entry = |fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    loop {
        let mut fds = [entry(fd), entry(stopped.as_raw_fd())];
        // SAFETY: `fds` is a valid array for the whole call. The devices, and so their
        // descriptor, are only dropped with the state, which this thread holds.
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            locked(state).failed = Some(format!("poll: {e}"));
            let _ = tell.write(&[1]);
            return;
        }
        if fds[1].revents != 0 {
            return;
        }
        let mut guard = locked(state);
        let s = &mut *guard;
        let Some(devices) = &mut s.devices else { return };
        let before = s.unread.len();
        let read = devices.read(screen, &mut s.unread);
        let to = s.lead.read(&s.unread[before..]);
        s.move_to(to);
        if to.is_some()
            && let Some(behind) = s.devices.as_mut().and_then(Devices::take_moved)
        {
            s.lag.record(behind);
        }
        let failed = read.is_err();
        s.failed = read.err();
        drop(guard);
        // Full means it's been told already.
        let _ = tell.write(&[1]);
        if failed {
            return;
        }
    }
}

/// Make the calling thread real-time, ahead of every ordinary one.
fn real_time() -> std::io::Result<()> {
    let param = libc::sched_param { sched_priority: PRIORITY };
    // SAFETY: plain calls on the calling thread with a valid `sched_param`.
    let rc = unsafe {
        libc::pthread_setschedparam(
            libc::pthread_self(),
            libc::SCHED_FIFO | libc::SCHED_RESET_ON_FORK,
            &param,
        )
    };
    if rc == 0 { Ok(()) } else { Err(std::io::Error::from_raw_os_error(rc)) }
}
