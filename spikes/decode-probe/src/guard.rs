//! `decode-probe --guard COMMAND…`: run a command that may hang the machine, with the
//! hardware watchdog set to reboot it if that happens.
//!
//! A decoder driver's bug can stop one processor for good, inside its interrupt handler,
//! while the others carry on. The network's interrupts go to the same processor, so the
//! machine looks dead, but a program elsewhere could still feed the watchdog. This one
//! feeds it only after running on every processor.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::process::Command;
use std::time::Duration;

/// `WDIOC_SETTIMEOUT`.
const SET_TIMEOUT: u64 = 0xc004_5706;
/// The most the Pi's takes is 15.
const SECONDS: i32 = 15;

/// Run this thread on these processors only.
fn pin(cpus: impl Iterator<Item = usize>) -> Result<(), String> {
    // SAFETY: plain libc calls on a set that lives here.
    let r = unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        cpus.for_each(|cpu| libc::CPU_SET(cpu, &mut set));
        libc::sched_setaffinity(0, size_of_val(&set), &set)
    };
    if r != 0 { Err(format!("sched_setaffinity: {}", std::io::Error::last_os_error())) } else { Ok(()) }
}

/// Returns once it has run on every processor, so never if one is stuck.
fn visit_all() -> Result<(), String> {
    // SAFETY: asks for a number.
    let cpus = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) } as usize;
    (0..cpus).try_for_each(|cpu| pin(cpu..cpu + 1))?;
    pin(0..cpus)
}

fn feed(dog: &mut File) -> Result<(), String> {
    dog.write_all(b".").map_err(|e| format!("feeding the watchdog: {e}"))
}

pub fn run(command: &[String]) -> Result<(), String> {
    let (program, args) = command.split_first().ok_or("--guard needs a command")?;
    visit_all()?;
    // Losing the terminal mustn't stop the feeding, which would reboot a healthy machine.
    // SAFETY: ignoring signals.
    unsafe {
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    let mut dog =
        OpenOptions::new().write(true).open("/dev/watchdog").map_err(|e| format!("/dev/watchdog: {e}"))?;
    let result = guarded(&mut dog, program, args);
    // Disarmed by this letter, then closing.
    dog.write_all(b"V").map_err(|e| format!("disarming the watchdog: {e}"))?;
    result
}

fn guarded(dog: &mut File, program: &str, args: &[String]) -> Result<(), String> {
    let mut seconds = SECONDS;
    // SAFETY: the ioctl reads and writes one int.
    if unsafe { libc::ioctl(dog.as_raw_fd(), SET_TIMEOUT as _, &mut seconds) } != 0 {
        return Err(format!("the watchdog's timeout: {}", std::io::Error::last_os_error()));
    }
    let mut child = Command::new(program).args(args).spawn().map_err(|e| format!("{program}: {e}"))?;
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            // Still there a moment later?
            std::thread::sleep(Duration::from_secs(1));
            visit_all()?;
            return if status.success() { Ok(()) } else { Err(format!("{program}: {status}")) };
        }
        visit_all()?;
        feed(dog)?;
        std::thread::sleep(Duration::from_secs(1));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn it_runs_on_every_processor_and_ends_free_to_run_on_any() {
        super::visit_all().unwrap();
        // SAFETY: asks for this thread's set.
        let (count, all) = unsafe {
            let mut set: libc::cpu_set_t = std::mem::zeroed();
            assert_eq!(libc::sched_getaffinity(0, size_of_val(&set), &mut set), 0);
            (libc::CPU_COUNT(&set), libc::sysconf(libc::_SC_NPROCESSORS_ONLN))
        };
        assert_eq!(i64::from(count), all);
    }
}
