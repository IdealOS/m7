//! What's kept: whether it's on, and the computers that have asked for control.

use std::path::{Path, PathBuf};

use computer_link::Peer;
use protocol::computers::{LendingComputer, MAX_COMPUTERS};
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Serialize, Deserialize)]
struct Kept {
    on: bool,
    computers: Vec<KeptComputer>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct KeptComputer {
    key: String,
    name: String,
    allowed: bool,
    seen: i64,
}

/// `computers.json`, written at each change.
pub struct Known {
    path: PathBuf,
    kept: Kept,
}

impl Known {
    /// Off, with no computers, if there's no file or it's damaged.
    pub fn load(path: &Path) -> Known {
        let kept = match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                log::warn!("computersd: {} is damaged, so no computer is allowed: {e}", path.display());
                Kept::default()
            }),
            Err(_) => Kept::default(),
        };
        Known { path: path.to_owned(), kept }
    }

    pub fn on(&self) -> bool {
        self.kept.on
    }

    pub fn set_on(&mut self, on: bool) {
        self.kept.on = on;
        self.save();
    }

    /// Whether `key` is allowed, or None if it isn't listed.
    pub fn allowed(&self, key: &str) -> Option<bool> {
        self.kept.computers.iter().find(|c| c.key == key).map(|c| c.allowed)
    }

    /// `peer` connected at `now`: list it, or note it was here. When the list is full
    /// the one waiting longest makes room; false if all of them are allowed.
    pub fn met(&mut self, peer: &Peer, now: i64) -> bool {
        let list = &mut self.kept.computers;
        if let Some(c) = list.iter_mut().find(|c| c.key == peer.key) {
            c.name.clone_from(&peer.name);
            c.seen = now;
        } else {
            if list.len() >= MAX_COMPUTERS {
                let waiting = list.iter().enumerate().filter(|(_, c)| !c.allowed);
                let Some(i) = waiting.min_by_key(|(_, c)| c.seen).map(|(i, _)| i) else { return false };
                list.remove(i);
            }
            list.push(KeptComputer {
                key: peer.key.clone(),
                name: peer.name.clone(),
                allowed: false,
                seen: now,
            });
        }
        self.save();
        true
    }

    /// False if there's no such computer.
    pub fn allow(&mut self, key: &str) -> bool {
        let Some(c) = self.kept.computers.iter_mut().find(|c| c.key == key) else { return false };
        c.allowed = true;
        self.save();
        true
    }

    /// False if there's no such computer.
    pub fn remove(&mut self, key: &str) -> bool {
        let before = self.kept.computers.len();
        self.kept.computers.retain(|c| c.key != key);
        let removed = self.kept.computers.len() < before;
        if removed {
            self.save();
        }
        removed
    }

    /// The list, with the one whose key is `controlling` marked.
    pub fn list(&self, controlling: Option<&str>) -> Vec<LendingComputer> {
        let show = |c: &KeptComputer| LendingComputer {
            key: c.key.clone(),
            name: c.name.clone(),
            allowed: c.allowed,
            controlling: controlling == Some(&c.key),
            seen: c.seen,
        };
        self.kept.computers.iter().map(show).collect()
    }

    fn save(&self) {
        let tmp = self.path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(&self.kept).unwrap_or_default();
        if let Err(e) = std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, &self.path)) {
            log::warn!("computersd: couldn't keep the computers in {}: {e}", self.path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(n: usize) -> Peer {
        Peer { key: format!("k{n}"), name: format!("Computer {n}") }
    }

    #[test]
    fn it_keeps_what_was_allowed_and_drops_who_waited_longest() {
        let dir = std::env::temp_dir().join(format!("computersd-known-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("computers.json");
        let _ = std::fs::remove_file(&path);
        let mut k = Known::load(&path);
        assert!(!k.on() && k.list(None).is_empty());
        k.set_on(true);
        for n in 0..MAX_COMPUTERS {
            assert!(k.met(&peer(n), n as i64));
        }
        assert!(k.allow("k0") && !k.allow("other"));
        // k1 has waited longest of those not allowed.
        assert!(k.met(&peer(50), 50));
        let k2 = Known::load(&path);
        assert!(k2.on());
        assert_eq!((k2.allowed("k0"), k2.allowed("k1"), k2.allowed("k50")), (Some(true), None, Some(false)));
        // Coming back changes the name, not whether it's allowed.
        k.met(&Peer { key: "k0".into(), name: "Studio".into() }, 60);
        let first = &k.list(Some("k0"))[0];
        assert_eq!((first.name.as_str(), first.allowed, first.controlling), ("Studio", true, true));
        for c in k.list(None) {
            k.allow(&c.key);
        }
        assert!(!k.met(&peer(51), 70), "nobody allowed is dropped");
        assert!(k.remove("k0") && !k.remove("k0"));
        std::fs::write(&path, "{").unwrap();
        assert!(!Known::load(&path).on());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
