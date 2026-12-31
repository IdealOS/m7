//! Which program the kernel stops first when memory runs out.
//!
//! Left alone, the kernel picks the largest program, which on this system is the web
//! engine or the compositor: losing the compositor takes every window with it. Each
//! program session starts gets a score (`/proc/PID/oom_score_adj`, -1000 to 1000, the
//! highest going first) by what losing it costs: an app is one window that session
//! starts again; a background service is started again and its clients retry; the
//! bus, the database, the compositor and session itself take the desktop down.
//!
//! The score is written after the program starts and is inherited by what it starts,
//! so a service's workers go with it.

//!
//! The order only helps if the kernel stops a program in time. Left alone it stops
//! one only when it can free nothing at all, and before that it spends minutes
//! swapping out memory that is in use: the desktop is frozen long before anything
//! is stopped (a web page that grew to 900 MB froze a 2 GB Pi for five minutes;
//! #1473). So session also tells the kernel to keep what was used in the last
//! second in memory, and to stop a program when it can't ([`keep_working_memory`]).

use crate::bus::Role;
use std::path::Path;

/// The kernel's setting for how long memory in use is kept from being swapped out
/// or dropped, in milliseconds. 0, the kernel's own default, is no protection.
pub const WORKING_MEMORY_FILE: &str = "/sys/kernel/mm/lru_gen/min_ttl_ms";

/// How long memory in use is kept: long enough that what the desktop touches every
/// frame stays, short enough that memory really idle can still be packed away.
pub const WORKING_MEMORY_MS: u32 = 1000;

/// An app: first to go.
pub const APP: i16 = 800;
/// The web engine: large, holds no state of its own, and starts again by itself.
pub const WEB: i16 = 600;
/// A background service.
pub const SERVICE: i16 = 200;
/// What the desktop can't run without.
pub const CORE: i16 = -800;
/// Session itself: last of all, since everything else goes with it.
pub const SESSION: i16 = -900;

/// The services the desktop can't run without, by their names in `session.conf`.
const CORE_SERVICES: [&str; 5] = ["bus", "compositor", "db", "perm", "secrets"];

/// The score for the service named `name` in `session.conf`.
pub fn score(name: &str, role: &Role) -> i16 {
    match role {
        Role::App(_) => APP,
        _ if CORE_SERVICES.contains(&name) => CORE,
        _ if name == "web" => WEB,
        // A shell or a tool with no bus connection is left as the kernel has it.
        Role::None => 0,
        _ => SERVICE,
    }
}

/// Give process `pid` its score. Best effort: only Linux has it, and a program that
/// has already exited has no file to write.
pub fn apply(pid: u32, score: i16) {
    if cfg!(target_os = "linux") {
        let _ = std::fs::write(format!("/proc/{pid}/oom_score_adj"), score.to_string());
    }
}

/// Have the kernel keep memory used in the last [`WORKING_MEMORY_MS`], through the
/// setting in `file`, unless it already keeps it for longer. Returns what the
/// setting was when this changed it. Session does this itself, at every start, so
/// that it holds whatever the system image's boot scripts did.
pub fn keep_working_memory(file: &Path) -> std::io::Result<Option<u32>> {
    let was: u32 = std::fs::read_to_string(file)?.trim().parse().unwrap_or(0);
    if was >= WORKING_MEMORY_MS {
        return Ok(None);
    }
    std::fs::write(file, WORKING_MEMORY_MS.to_string())?;
    Ok(Some(was))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn working_memory_is_kept_for_a_second_unless_already_kept_for_longer() {
        let dir = std::env::temp_dir().join(format!("session-killorder-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("min_ttl_ms");
        // The kernel's default: no protection.
        std::fs::write(&file, "0\n").unwrap();
        assert_eq!(keep_working_memory(&file).unwrap(), Some(0));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "1000");
        // Already set: left alone, and so is a longer time someone chose.
        assert_eq!(keep_working_memory(&file).unwrap(), None);
        std::fs::write(&file, "5000\n").unwrap();
        assert_eq!(keep_working_memory(&file).unwrap(), None);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "5000\n");
        // A kernel without the setting says so, and nothing is made.
        let missing = dir.join("absent");
        assert!(keep_working_memory(&missing).is_err());
        assert!(!missing.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn apps_go_first_then_services_and_the_desktops_core_last() {
        let app = score("org.moxon-os.notes", &Role::App("org.moxon-os.notes".into()));
        let web = score("web", &Role::System);
        let mail = score("mail", &Role::System);
        let core = ["bus", "compositor", "db", "perm", "secrets"].map(|n| score(n, &Role::System));
        assert!(app > web && web > mail && mail > 0);
        assert!(core.iter().all(|s| *s == CORE) && CORE < 0 && SESSION < CORE);
        assert_eq!(score("bus", &Role::Broker), CORE);
        // An app that happens to be called "db" is still an app.
        assert_eq!(score("db", &Role::App("db".into())), APP);
        assert_eq!(score("shell", &Role::None), 0);
    }
}
