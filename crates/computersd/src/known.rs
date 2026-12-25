//! What's kept: what's on, and the computers that have asked for something.

use std::path::{Path, PathBuf};

use computer_link::Peer;
use protocol::computers::{LendingComputer, MAX_COMPUTERS, Permission};
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Serialize, Deserialize)]
struct Kept {
    /// Whether computers may control this one.
    on: bool,
    /// Whether they may show their messages here.
    #[serde(default)]
    messages: bool,
    computers: Vec<KeptComputer>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct KeptComputer {
    key: String,
    name: String,
    /// Whether it may, or None if it hasn't asked. `allowed` before there was anything
    /// else to allow.
    #[serde(default, alias = "allowed", skip_serializing_if = "Option::is_none")]
    control: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    messages: Option<bool>,
    seen: i64,
}

impl KeptComputer {
    fn may(&mut self, what: Permission) -> &mut Option<bool> {
        match what {
            Permission::Control => &mut self.control,
            Permission::Messages => &mut self.messages,
        }
    }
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

    /// Whether computers may do `what` here at all.
    pub fn on(&self, what: Permission) -> bool {
        match what {
            Permission::Control => self.kept.on,
            Permission::Messages => self.kept.messages,
        }
    }

    /// Whether there's anything to listen for.
    pub fn listening(&self) -> bool {
        self.kept.on || self.kept.messages
    }

    pub fn set_on(&mut self, what: Permission, on: bool) {
        match what {
            Permission::Control => self.kept.on = on,
            Permission::Messages => self.kept.messages = on,
        }
        self.save();
    }

    /// Whether `key` may do `what` now: None if that's off, or it hasn't asked.
    pub fn allowed(&self, key: &str, what: Permission) -> Option<bool> {
        let c = self.kept.computers.iter().find(|c| c.key == key).filter(|_| self.on(what))?;
        match what {
            Permission::Control => c.control,
            Permission::Messages => c.messages,
        }
    }

    /// The computers that may do `what` now.
    pub fn all_allowed(&self, what: Permission) -> Vec<String> {
        let keys = self.kept.computers.iter().map(|c| c.key.clone());
        keys.filter(|k| self.allowed(k, what) == Some(true)).collect()
    }

    /// Whether `key` has asked to do `what`, and wasn't removed since.
    pub fn has_asked(&self, key: &str, what: Permission) -> bool {
        self.kept.computers.iter().filter(|c| c.key == key).any(|c| match what {
            Permission::Control => c.control.is_some(),
            Permission::Messages => c.messages.is_some(),
        })
    }

    /// `peer` asked at `now` to do `what`: list it, or note it was here. When the list is
    /// full the one waiting longest makes room; false if all of them are allowed something.
    pub fn met(&mut self, peer: &Peer, what: Permission, now: i64) -> bool {
        let list = &mut self.kept.computers;
        if let Some(c) = list.iter_mut().find(|c| c.key == peer.key) {
            c.name.clone_from(&peer.name);
            c.seen = now;
            c.may(what).get_or_insert(false);
        } else {
            if list.len() >= MAX_COMPUTERS {
                let waiting = list
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| c.control != Some(true) && c.messages != Some(true));
                let Some(i) = waiting.min_by_key(|(_, c)| c.seen).map(|(i, _)| i) else { return false };
                list.remove(i);
            }
            let mut c = KeptComputer {
                key: peer.key.clone(),
                name: peer.name.clone(),
                control: None,
                messages: None,
                seen: now,
            };
            *c.may(what) = Some(false);
            list.push(c);
        }
        self.save();
        true
    }

    /// What was asked for, by a computer that has.
    fn asked(&mut self, key: &str, what: Permission) -> Option<&mut Option<bool>> {
        let c = self.kept.computers.iter_mut().find(|c| c.key == key)?;
        Some(c.may(what)).filter(|may| may.is_some())
    }

    /// False if no such computer has asked.
    pub fn allow(&mut self, key: &str, what: Permission) -> bool {
        let Some(may) = self.asked(key, what) else { return false };
        *may = Some(true);
        self.save();
        true
    }

    /// Take it back, and forget that it asked. False if no such computer has.
    pub fn remove(&mut self, key: &str, what: Permission) -> bool {
        let Some(may) = self.asked(key, what) else { return false };
        *may = None;
        self.kept.computers.retain(|c| c.control.is_some() || c.messages.is_some());
        self.save();
        true
    }

    /// The list, with the one whose key is `controlling` marked, and those `sharing`.
    pub fn list(&self, controlling: Option<&str>, sharing: impl Fn(&str) -> bool) -> Vec<LendingComputer> {
        let show = |c: &KeptComputer| LendingComputer {
            key: c.key.clone(),
            name: c.name.clone(),
            control: c.control,
            controlling: controlling == Some(&c.key),
            messages: c.messages,
            sharing: sharing(&c.key),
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
        use Permission::{Control, Messages};
        let dir = std::env::temp_dir().join(format!("computersd-known-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("computers.json");
        let _ = std::fs::remove_file(&path);
        let mut k = Known::load(&path);
        let list = |k: &Known| k.list(Some("k0"), |_| false);
        assert!(!k.on(Control) && list(&k).is_empty());
        k.set_on(Control, true);
        for n in 0..MAX_COMPUTERS {
            assert!(k.met(&peer(n), Control, n as i64));
        }
        assert!(k.allow("k0", Control) && !k.allow("other", Control));
        // k1 has waited longest of those not allowed.
        assert!(k.met(&peer(50), Control, 50));
        let k2 = Known::load(&path);
        let may = |key| k2.allowed(key, Control);
        assert_eq!((may("k0"), may("k1"), may("k50")), (Some(true), None, Some(false)));
        // Coming back changes the name, not whether it's allowed.
        k.met(&Peer { key: "k0".into(), name: "Studio".into() }, Control, 60);
        let first = &list(&k)[0];
        assert_eq!((first.name.as_str(), first.control, first.controlling), ("Studio", Some(true), true));
        for c in list(&k) {
            k.allow(&c.key, Control);
        }
        assert!(!k.met(&peer(51), Control, 70), "nobody allowed is dropped");
        assert!(k.remove("k0", Control) && !k.remove("k0", Control));

        // Control gives nothing else, nor is taken back with it.
        assert!(!k.allow("k2", Messages), "it hasn't asked");
        assert!(k.met(&peer(2), Messages, 80) && k.allow("k2", Messages));
        assert_eq!(k.allowed("k2", Messages), None, "that's off");
        k.set_on(Messages, true);
        assert_eq!(k.all_allowed(Messages), ["k2"]);
        assert!(k.remove("k2", Messages));
        assert_eq!((k.allowed("k2", Messages), k.allowed("k2", Control)), (None, Some(true)));

        // As it was written before there were messages.
        std::fs::write(
            &path,
            r#"{"on":true,"computers":[{"key":"k","name":"Mac","allowed":true,"seen":1}]}"#,
        )
        .unwrap();
        let k = Known::load(&path);
        assert_eq!((k.allowed("k", Control), k.on(Messages)), (Some(true), false));
        assert_eq!(list(&k)[0].messages, None);
        std::fs::write(&path, "{").unwrap();
        assert!(!Known::load(&path).on(Control));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
