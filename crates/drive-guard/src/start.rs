//! session's side: starting the helper before a sleep, and hearing from it after.

use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::Duration;

/// What the helper says once it has all it needs, and once the drive has answered.
pub(crate) const READY: &str = "ready";
pub(crate) const FINE: &str = "fine";

/// How long it gets to be ready. The drive is there, or nothing would run.
const GET_READY: Duration = Duration::from_secs(10);

/// A helper that's ready, in memory. Dropped, it ends.
pub struct Helper {
    child: Child,
    to: ChildStdin,
    from: BufReader<ChildStdout>,
}

impl Helper {
    /// Start `program`, which calls [`crate::run`] for [`crate::ARGUMENT`], and wait
    /// until it's ready. An error means the sleep goes without. `before` is what the
    /// helpers at the wakes before said.
    pub fn start(program: &str, compositor: Option<u32>, before: &[String]) -> Result<Helper, String> {
        let mut child = Command::new(program)
            .args([crate::ARGUMENT, &compositor.unwrap_or(0).to_string()])
            .args(before)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("can't start {program}: {e}"))?;
        let (to, from) = (child.stdin.take().expect("piped"), child.stdout.take().expect("piped"));
        let mut helper = Helper { child, to, from: BufReader::new(from) };
        if !helper.says_something(GET_READY) {
            return Err("the helper isn't ready in time".into());
        }
        match helper.line() {
            said if said == READY => Ok(helper),
            said => Err(said),
        }
    }

    /// The machine is awake: wait for the drive to answer, and return what the helper
    /// says about that. If the drive is gone this never returns: the helper takes over.
    pub fn woke(mut self) -> Result<String, String> {
        // It sees that for itself, but for a sleep too short for the clocks to show.
        let _ = self.to.write_all(b"\n");
        match self.line() {
            said if said.starts_with(FINE) => Ok(said),
            said => Err(said),
        }
    }

    fn says_something(&self, within: Duration) -> bool {
        let mut fd = libc::pollfd { fd: self.from.get_ref().as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd, for the length of the call.
        unsafe { libc::poll(&mut fd, 1, within.as_millis() as libc::c_int) == 1 }
    }

    fn line(&mut self) -> String {
        let mut line = String::new();
        match self.from.read_line(&mut line) {
            Ok(0) => "the helper ended".into(),
            Ok(_) => line.trim_end().to_owned(),
            Err(e) => format!("can't hear the helper: {e}"),
        }
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A program that does what `script` says in place of the helper.
    fn program(name: &str, script: &str) -> String {
        let at = std::env::temp_dir().join(format!("drive-guard-{name}-{}", std::process::id()));
        std::fs::write(&at, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o755)).unwrap();
        at.to_string_lossy().into_owned()
    }

    /// One test, as a program started by another at the same moment could hold a script
    /// open for writing, and then Linux won't run it.
    #[test]
    fn it_gets_ready_and_says_how_the_drive_is() {
        let good = program(
            "good",
            "[ \"$1 $2 $3\" = '--drive-guard 7 a b' ] && echo ready; read x; echo fine after 3 ms",
        );
        let before = ["a b".to_owned()];
        assert_eq!(Helper::start(&good, Some(7), &before).unwrap().woke().unwrap(), "fine after 3 ms");
        // Not needed after all, it's stopped at once.
        drop(Helper::start(&good, Some(7), &before).unwrap());
        std::fs::remove_file(good).unwrap();

        // One that can't help says why.
        let no = program("no", "echo Moxon is not on a drive");
        assert_eq!(Helper::start(&no, None, &[]).err().unwrap(), "Moxon is not on a drive");
        let dies = program("dies", "echo ready; exec <&-; exit 1");
        assert_eq!(Helper::start(&dies, None, &[]).unwrap().woke().unwrap_err(), "the helper ended");
        assert!(Helper::start("/nonexistent", None, &[]).is_err());
        for p in [no, dies] {
            std::fs::remove_file(p).unwrap();
        }
    }
}
