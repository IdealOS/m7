//! Scheduling priority for audiod's threads, so the sound keeps playing when the
//! rest of the system is busy.
//!
//! The output holds only about 100 ms of sound (see `output::PERIOD`), and its
//! callback must run every period to refill it. At the default priority it
//! shares the CPU with everything else, and a web page loading in Servo, with a
//! thread per core busy for seconds, can keep it waiting past that: the device
//! runs dry and the music stutters. So:
//!
//! - the output's callback thread runs real-time ([`SCHED_FIFO`](libc::SCHED_FIFO)),
//!   ahead of every ordinary thread. It's safe to: the mixer it runs never
//!   blocks or allocates, and sleeps in ALSA's `poll` between periods, so it
//!   takes a sliver of one core;
//! - the decoder threads run at a raised nice level. They keep 2 s queued
//!   (`output::RING_SECONDS`), so they only need a fair share, not to preempt.
//!
//! Both need root or `CAP_SYS_NICE`, which audiod has on the device. Where it
//! doesn't (a developer's machine), the threads keep their priority, which is
//! logged once and otherwise harmless.

/// The output callback's real-time priority, of 1 to 99: above the kernel's
/// threaded interrupt handlers' default of 50, which a sound card's own
/// interrupt runs below, but well below the kernel's watchdogs at 99.
#[cfg(target_os = "linux")]
const OUTPUT_RT_PRIORITY: libc::c_int = 70;

/// The decoder threads' nice level (-20 highest, 0 the default).
#[cfg(target_os = "linux")]
const DECODER_NICE: libc::c_int = -10;

/// Make the calling thread (the sound output's callback) real-time, or failing
/// that, as high as its nice level goes. Returns what it did, for the log.
pub fn promote_output_thread() -> Result<&'static str, String> {
    #[cfg(target_os = "linux")]
    {
        let param = libc::sched_param { sched_priority: OUTPUT_RT_PRIORITY };
        // SAFETY: plain calls on the calling thread with a valid `sched_param`.
        let rc = unsafe {
            libc::pthread_setschedparam(
                libc::pthread_self(),
                libc::SCHED_FIFO | libc::SCHED_RESET_ON_FORK,
                &param,
            )
        };
        if rc == 0 {
            return Ok("real-time (SCHED_FIFO 70)");
        }
        let fifo = std::io::Error::from_raw_os_error(rc);
        match set_thread_nice(-20) {
            Ok(()) => Ok("nice -20 (real-time refused)"),
            Err(e) => Err(format!("real-time: {fifo}; nice: {e}")),
        }
    }
    #[cfg(not(target_os = "linux"))]
    Ok("the system's own (not Linux)")
}

/// Raise the calling thread (a decoder) above ordinary threads' fair share.
pub fn raise_decoder_thread() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    return set_thread_nice(DECODER_NICE).map_err(|e| e.to_string());
    #[cfg(not(target_os = "linux"))]
    Ok(())
}

/// Linux keeps a nice level per thread: `setpriority` on a thread id sets just
/// that thread's.
#[cfg(target_os = "linux")]
fn set_thread_nice(nice: libc::c_int) -> std::io::Result<()> {
    // SAFETY: gettid has no preconditions; setpriority is given this thread's id.
    let rc = unsafe {
        let tid = libc::gettid();
        libc::setpriority(libc::PRIO_PROCESS, tid as libc::id_t, nice)
    };
    if rc == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn promoting_a_thread_never_panics_with_or_without_privilege() {
        // Run on a thread of its own, so the test runner's threads keep theirs.
        let out = std::thread::spawn(promote_output_thread).join().expect("thread");
        // Root (CI containers often are) promotes it; others are refused. Either is fine.
        if let Ok(how) = out {
            assert!(!how.is_empty());
        }
        let _ = std::thread::spawn(raise_decoder_thread).join().expect("thread");
    }
}
