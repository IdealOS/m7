//! Holding a worker still while the desktop is busy: what [`Hold`] stops when an
//! import starts, and lets carry on when it's done.
//!
//! The lowest CPU priority isn't enough to keep a model out of the way. It only
//! decides who gets a core; on whichever cores are left the model still streams
//! through the memory and the cache the Pi's four cores share, and everything else
//! takes about twice as long. So the worker's process is stopped (`SIGSTOP`), and
//! picks up where it was.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Whether workers are held, and the one running, if any.
#[derive(Default)]
pub struct Hold(Mutex<State>);

#[derive(Default)]
struct State {
    /// The worker's process id: only while it's running and not yet waited for, so
    /// a signal can't reach a process that has since taken its number.
    worker: Option<libc::pid_t>,
    /// Since when workers are held.
    since: Option<Instant>,
    /// How long the worker was held before that.
    before: Duration,
}

impl Hold {
    /// Hold the worker (and any started until it's let go), or let it carry on.
    pub fn set(&self, held: bool) {
        let mut s = self.lock();
        match (held, s.since) {
            (true, None) => {
                s.since = Some(Instant::now());
                s.signal(libc::SIGSTOP);
            }
            (false, Some(since)) => {
                s.before += since.elapsed();
                s.since = None;
                s.signal(libc::SIGCONT);
            }
            _ => {}
        }
    }

    /// `pid`, a child just started, is the worker until the answer is dropped, which
    /// must be before it's waited for.
    pub fn worker(&self, pid: u32) -> Worker<'_> {
        let mut s = self.lock();
        s.worker = libc::pid_t::try_from(pid).ok();
        s.before = Duration::ZERO;
        if s.since.is_some() {
            s.since = Some(Instant::now());
            s.signal(libc::SIGSTOP);
        }
        Worker(self)
    }

    /// How long the worker has been held since it started.
    pub fn held_for(&self) -> Duration {
        let s = self.lock();
        s.before + s.since.map_or(Duration::ZERO, |since| since.elapsed())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    fn signal(&self, signal: libc::c_int) {
        if let Some(pid) = self.worker {
            // SAFETY: kill(2) takes only numbers; the pid is a child not yet waited for.
            unsafe { libc::kill(pid, signal) };
        }
    }
}

/// A worker [`Hold`] stops and lets go. Once this is dropped it's left alone.
pub struct Worker<'a>(&'a Hold);

impl Drop for Worker<'_> {
    fn drop(&mut self) {
        self.0.lock().worker = None;
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc;

    use super::*;

    /// `cat`, and what it says, a byte at a time as it comes.
    fn cat() -> (Child, mpsc::Receiver<u8>) {
        let mut child =
            Command::new("cat").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("cat");
        let mut out = child.stdout.take().expect("stdout");
        let (send, said) = mpsc::channel();
        std::thread::spawn(move || {
            let mut byte = [0];
            while out.read_exact(&mut byte).is_ok() && send.send(byte[0]).is_ok() {}
        });
        (child, said)
    }

    const SOON: Duration = Duration::from_secs(10);
    const A_WHILE: Duration = Duration::from_millis(200);

    #[test]
    fn a_worker_stops_while_held_and_carries_on_after() {
        let hold = Hold::default();
        let (mut child, said) = cat();
        let mut to = child.stdin.take().expect("stdin");
        let worker = hold.worker(child.id());
        to.write_all(b"a").unwrap();
        assert_eq!(said.recv_timeout(SOON), Ok(b'a'));
        assert_eq!(hold.held_for(), Duration::ZERO);

        hold.set(true);
        hold.set(true); // again changes nothing
        to.write_all(b"b").unwrap();
        assert!(said.recv_timeout(A_WHILE).is_err(), "held: it reads nothing");
        assert!(hold.held_for() >= A_WHILE);

        hold.set(false);
        assert_eq!(said.recv_timeout(SOON), Ok(b'b'), "it picks up where it was");
        let held = hold.held_for();
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(hold.held_for(), held, "time let go doesn't count");

        drop(worker);
        hold.set(true);
        to.write_all(b"c").unwrap();
        assert_eq!(said.recv_timeout(SOON), Ok(b'c'), "no longer the worker, it's left alone");
        drop(to);
        child.wait().unwrap();
    }

    #[test]
    fn a_worker_started_while_held_waits_and_a_held_one_can_be_killed() {
        let hold = Hold::default();
        hold.set(true);
        let (mut child, said) = cat();
        let mut to = child.stdin.take().expect("stdin");
        let worker = hold.worker(child.id());
        assert!(hold.held_for() < SOON, "counted from when it started");
        to.write_all(b"a").unwrap();
        assert!(said.recv_timeout(A_WHILE).is_err());
        drop(worker);
        child.kill().unwrap();
        assert!(!child.wait().unwrap().success());
    }
}
