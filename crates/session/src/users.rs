//! Running a service as a user of its own, and not as root.
//!
//! Session is root (init starts it), and so was everything it started: one bug in
//! any service was a bug in the whole system (#1437). A service's line in
//! `session.conf` can now say who it runs as and what is its to write:
//!
//! ```text
//! weather  always  bus=system  user=2101  owns=/data/weather  /usr/libexec/moxon/dev-exec weatherd
//! ```
//!
//! `user=N` is a number, the user and the group both, and not a name: names live
//! in the system image's `/etc/passwd`, which a deploy doesn't replace, and a
//! number needs no entry there. Each service gets its own, so that one service
//! can't read another's files; they are written in `session.conf`, where the next
//! free one is plain to see. `owns=PATH` (any number of them) is a folder that is
//! the service's: before each start session makes it if it isn't there and gives
//! it, and what's in it, to the service's user, which also moves over what root
//! wrote there before the service had a user.
//!
//! Two more words, for the services that drive hardware. `groups=N,M` adds
//! groups, by number: the kernel's device nodes belong to groups (sound to 29,
//! `audio`; video and the display to 28, `video`), and a service in the group can
//! open them without being root. `nice=N` lets the service raise its threads'
//! priority as far as nice level N (audiod plays at -20), which otherwise only
//! root may: session raises the service's limit before it starts.
//!
//! A service keeps its bus connection (session opens it and hands it over), can
//! read what everyone can (its program, the system's files) and can use the
//! network. It can't write outside what it owns, read other services' folders
//! (they are private to their users), or do what only root may.
//!
//! Only a session that is root can do this: elsewhere (on a Mac, under
//! `tools/hosted-session`) the service runs as session's own user, and session
//! says so once.

use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// Who a service runs as, and the folders that are its own.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Own {
    /// The user and group, by number. Never 0: that's root, which is what no
    /// `user=` means.
    pub user: Option<u32>,
    pub owns: Vec<PathBuf>,
    /// Groups it is in besides its own, by number.
    pub groups: Vec<u32>,
    /// The highest priority (lowest nice level, -20 to 19) it may give its threads.
    pub nice: Option<i32>,
}

impl Own {
    /// Take `word` if it's `user=N`, `owns=/PATH`, `groups=N,M` or `nice=N`:
    /// whether it was one.
    pub fn take(&mut self, word: &str) -> Result<bool, String> {
        if let Some(n) = word.strip_prefix("user=") {
            let user: u32 = n.parse().map_err(|_| format!("user= takes a number, not {n}"))?;
            if user == 0 {
                return Err("user=0 is root: leave user= out for a service that must be root".into());
            }
            self.user = Some(user);
            return Ok(true);
        }
        if let Some(list) = word.strip_prefix("groups=") {
            for n in list.split(',') {
                match n.parse() {
                    Ok(0) => {
                        return Err(
                            "group 0 is root's: a service in it can write what root's group can".into()
                        );
                    }
                    Ok(group) => self.groups.push(group),
                    Err(_) => return Err(format!("groups= takes numbers with commas between, not {list}")),
                }
            }
            return Ok(true);
        }
        if let Some(n) = word.strip_prefix("nice=") {
            match n.parse() {
                Ok(nice) if (-20..=19).contains(&nice) => self.nice = Some(nice),
                _ => return Err(format!("nice= takes a level from -20 to 19, not {n}")),
            }
            return Ok(true);
        }
        if let Some(path) = word.strip_prefix("owns=") {
            if !path.starts_with('/') || path == "/" {
                return Err(format!("owns= takes an absolute path to a folder, not {path}"));
            }
            // A /data/session.conf from before the rename to Moxon (#1597) names the
            // service's folder in /run by its old name; the service uses the new one.
            let path = path.replacen("/run/idealos-", "/run/moxon-", 1);
            self.owns.push(PathBuf::from(path));
            return Ok(true);
        }
        Ok(false)
    }

    /// What a line that has `owns=` must also have.
    pub fn check(&self) -> Result<(), String> {
        if self.user.is_none() && !self.owns.is_empty() {
            return Err("owns= needs a user=: root owns everything already".into());
        }
        if self.user.is_none() && (!self.groups.is_empty() || self.nice.is_some()) {
            return Err("groups= and nice= need a user=: root may do both already".into());
        }
        Ok(())
    }

    /// Have `cmd` start as the user: its groups, its priority limit, then the
    /// user itself, in the new process before the program runs. Only root can.
    pub fn apply(&self, cmd: &mut std::process::Command) {
        use std::os::unix::process::CommandExt;
        let Some(user) = self.user else { return };
        let groups: Vec<libc::gid_t> = self.groups.iter().map(|g| *g as libc::gid_t).collect();
        // The limit counts up from 1 at nice 19: 20 - nice (setrlimit(2)). Linux
        // only: elsewhere session isn't root, and this isn't reached.
        let nice = self.nice.map(|n| (20 - n) as libc::rlim_t);
        // SAFETY: the closure runs between fork and exec and makes only system
        // calls, on values built before the fork (no allocation, no locks).
        unsafe {
            cmd.pre_exec(move || {
                let fail = || Err(std::io::Error::last_os_error());
                #[cfg(target_os = "linux")]
                if let Some(limit) = nice {
                    let limit = libc::rlimit { rlim_cur: limit, rlim_max: limit };
                    if libc::setrlimit(libc::RLIMIT_NICE, &limit) != 0 {
                        return fail();
                    }
                }
                #[cfg(not(target_os = "linux"))]
                let _ = nice;
                // Groups first, replacing root's: once it isn't root it can't.
                if libc::setgroups(groups.len() as _, groups.as_ptr()) != 0
                    || libc::setgid(user) != 0
                    || libc::setuid(user) != 0
                {
                    return fail();
                }
                Ok(())
            });
        }
    }

    /// Before the service starts: make its folders and give them to its user.
    /// What couldn't be done is returned to be logged; the service starts all the
    /// same, and says what it can't write.
    pub fn prepare(&self) -> Vec<String> {
        let Some(user) = self.user else { return Vec::new() };
        self.owns.iter().filter_map(|dir| give(dir, user).err()).collect()
    }
}

/// Make `dir`, private to its owner, and give it and everything in it to `user`
/// (and the group of the same number). The whole folder is looked through each
/// time, and only what isn't the user's is changed: root may have put a file
/// there since (a restore, a copy over SSH) that the service couldn't then write.
/// Looking is cheap: the database's 3,800 files take 20 ms on a Pi 4.
fn give(dir: &Path, user: u32) -> Result<(), String> {
    let say = |e: std::io::Error| format!("{}: {e}", dir.display());
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(say)?;
    give_all(dir, user).map_err(say)?;
    // Others could read what root made here: not any more.
    let mut mode = std::fs::metadata(dir).map_err(say)?.permissions();
    if mode.mode() & 0o077 != 0 {
        mode.set_mode(mode.mode() & 0o700);
        std::fs::set_permissions(dir, mode).map_err(say)?;
    }
    Ok(())
}

/// `path` and everything under it to `user`, where it isn't already. Links are
/// given themselves, and not followed: one in a service's folder mustn't hand the
/// service a file elsewhere.
fn give_all(path: &Path, user: u32) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.uid() != user || meta.gid() != user {
        std::os::unix::fs::lchown(path, Some(user), Some(user))?;
    }
    if meta.is_dir() {
        for entry in std::fs::read_dir(path)? {
            give_all(&entry?.path(), user)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_says_who_a_service_runs_as_and_what_it_owns() {
        let mut own = Own::default();
        assert_eq!(own.take("user=2101"), Ok(true));
        assert_eq!(own.take("owns=/data/weather"), Ok(true));
        assert_eq!(own.take("owns=/data/weather-cache"), Ok(true));
        assert_eq!(own.take("owns=/run/idealos-speech"), Ok(true), "from before the rename");
        assert_eq!(own.take("bus=system"), Ok(false), "another word: not taken");
        assert_eq!(own.take("/usr/bin/weatherd"), Ok(false));
        let owns = vec![
            PathBuf::from("/data/weather"),
            PathBuf::from("/data/weather-cache"),
            PathBuf::from("/run/moxon-speech"),
        ];
        assert_eq!(own, Own { user: Some(2101), owns, ..Own::default() });
        assert_eq!(own.check(), Ok(()));
    }

    #[test]
    fn a_line_says_which_groups_and_how_high_a_priority() {
        let mut own = Own::default();
        for word in ["user=2121", "groups=29,28", "nice=-20"] {
            assert_eq!(own.take(word), Ok(true), "{word}");
        }
        assert_eq!(own, Own { user: Some(2121), owns: vec![], groups: vec![29, 28], nice: Some(-20) });
        assert_eq!(own.check(), Ok(()));
        for bad in ["groups=audio", "groups=0", "groups=29,", "nice=-21", "nice=high"] {
            assert!(Own::default().take(bad).is_err(), "{bad}");
        }
        let mut rootly = Own::default();
        rootly.take("groups=29").unwrap();
        assert!(rootly.check().unwrap_err().contains("need a user="));
    }

    #[test]
    fn what_makes_no_sense_is_refused() {
        let take = |word: &str| Own::default().take(word).unwrap_err();
        assert!(take("user=weather").contains("takes a number"), "names aren't in the image");
        assert!(take("user=0").contains("root"));
        assert!(take("owns=data/weather").contains("absolute path"));
        assert!(take("owns=/").contains("absolute path"));
        let mut owns_only = Own::default();
        owns_only.take("owns=/data/weather").unwrap();
        assert!(owns_only.check().unwrap_err().contains("needs a user="));
    }

    #[test]
    fn a_services_folders_are_made_private_and_given_to_it() {
        let root = std::env::temp_dir().join(format!("session-users-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // SAFETY: getuid(2) takes nothing and can't fail.
        let me = unsafe { libc::getuid() };
        // Giving to oneself is all a test that isn't root can do; the group of the
        // same number may not be ours to give, so this covers making the folders,
        // and that nothing is touched when they're the user's already.
        let dir = root.join("state/inner");
        let own = Own { user: Some(me), owns: vec![dir.clone()], ..Own::default() };
        let problems = own.prepare();
        let meta = std::fs::metadata(&dir).unwrap();
        assert!(meta.is_dir());
        assert_eq!(meta.permissions().mode() & 0o777, 0o700, "private to its owner");
        if meta.gid() == me {
            assert_eq!(problems, Vec::<String>::new());
            assert_eq!(own.prepare(), Vec::<String>::new(), "theirs already: nothing to do");
        }
        // No user: nothing is made.
        let untouched = root.join("other");
        assert_eq!(
            Own { user: None, owns: vec![untouched.clone()], ..Own::default() }.prepare(),
            Vec::<String>::new()
        );
        assert!(!untouched.exists());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
