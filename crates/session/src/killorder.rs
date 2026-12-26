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

use crate::bus::Role;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_go_first_then_services_and_the_desktops_core_last() {
        let app = score("org.idealos.notes", &Role::App("org.idealos.notes".into()));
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
