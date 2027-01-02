//! Objects that are to go for good, after a wait.
//!
//! Devices can't delete ([`crate::registry::Role::Device`]), so a stolen one can't
//! destroy the vault's backups. But the user may erase a file from every device and
//! want the server's copy gone too. So a device may **ask** for an object to go: it
//! stays for [`crate::server::Config::removal_wait`] (30 days), by the server's clock,
//! and then the server deletes it. Until then nothing has changed, and it's called off by
//!
//! - any device uploading the object again, which one that still needs it does;
//! - `backup-server keep`, by hand;
//! - `backup-server revoke`, for everything the revoked credential asked for.
//!
//! An object may hold more than what was erased (a pack of documents and thumbnails).
//! For that, a device sends a **replacement** the same size, with what was erased blanked
//! out, which takes the object's place after the wait. Every step waits its own
//! time: one asked for today can't ride on one that's nearly due.
//!
//! ```text
//! DATA/vaults/<vault>/removals/<name>.json      a [`Removal`]
//! DATA/vaults/<vault>/removals/<name>.<sha256>  a replacement waiting
//! DATA/vaults/<vault>/removals/lock             held by whoever changes them (the CLI too)
//! ```
//!
//! What was removed stays listed, so a restore of an older backup can tell a file that
//! was erased from one that's lost.

use crate::store::{Kind, Store, TmpFile};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// One request, waiting.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Step {
    /// When it was asked for and when it's done, in Unix seconds.
    pub asked: u64,
    pub due: u64,
    /// The key that asked.
    pub by: String,
    /// The SHA-256 of what replaces the object, or none to delete it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Removed {
    /// Unix seconds.
    pub at: u64,
    /// Whether it was replaced (part of it was erased) rather than deleted.
    pub replaced: bool,
}

/// What's to happen to an object, and what has.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Removal {
    /// In the order they were asked for.
    #[serde(default)]
    pub pending: Vec<Step>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed: Option<Removed>,
}

/// What came of asking.
#[derive(Debug, PartialEq, Eq)]
pub enum Asked {
    /// It goes at this time (Unix seconds).
    Due(u64),
    /// There's no such object.
    NotStored,
    /// The replacement was made from something other than what's newest here.
    Stale,
    /// The replacement isn't the object's size.
    WrongSize,
}

/// A replacement as uploaded.
pub struct Replacement {
    pub file: TmpFile,
    pub sha256: String,
    /// The SHA-256 of the waiting replacement it was made from, or empty if it was made
    /// from the object itself: so two devices can't undo each other's.
    pub over: String,
}

pub struct Removals {
    vaults: PathBuf,
}

impl Removals {
    pub fn new(data: &Path) -> Removals {
        Removals { vaults: data.join("vaults") }
    }

    fn dir(&self, vault: &str) -> PathBuf {
        self.vaults.join(vault).join("removals")
    }

    /// Hold `vault`'s removals still; none if it has never had any.
    fn lock(&self, vault: &str) -> io::Result<Option<File>> {
        let file = match OpenOptions::new().write(true).open(self.dir(vault).join("lock")) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        file.lock()?;
        Ok(Some(file))
    }

    fn replacement(&self, vault: &str, name: &str, sha256: &str) -> PathBuf {
        self.dir(vault).join(format!("{name}.{sha256}"))
    }

    pub fn get(&self, vault: &str, name: &str) -> io::Result<Removal> {
        match fs::read(self.dir(vault).join(format!("{name}.json"))) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("removal {name}: {e}"))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Removal::default()),
            Err(e) => Err(e),
        }
    }

    /// Where the newest replacement waiting for `name` is.
    pub fn newest(&self, vault: &str, name: &str) -> io::Result<Option<PathBuf>> {
        let sha = self.get(vault, name)?.pending.into_iter().rev().find_map(|s| s.replacement);
        Ok(sha.map(|sha| self.replacement(vault, name, &sha)))
    }

    fn set(&self, vault: &str, name: &str, removal: &Removal) -> io::Result<()> {
        let dir = self.dir(vault);
        let path = dir.join(format!("{name}.json"));
        if *removal == Removal::default() {
            return match fs::remove_file(&path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        let tmp = dir.join(format!("{name}.json.tmp"));
        let mut file = File::create(&tmp)?;
        file.write_all(&serde_json::to_vec(removal).map_err(io::Error::other)?)?;
        file.sync_all()?;
        fs::rename(&tmp, &path)?;
        File::open(&dir)?.sync_all()
    }

    /// Ask for object `name` to go at `due`, or for `with` to take its place.
    pub fn ask(
        &self,
        store: &Store,
        vault: &str,
        name: &str,
        step: Step,
        with: Option<Replacement>,
    ) -> io::Result<Asked> {
        let dir = self.dir(vault);
        fs::create_dir_all(&dir)?;
        OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("lock"))?;
        let _held = self.lock(vault)?;
        let Some(size) = store.size(vault, Kind::Object, name)? else { return Ok(Asked::NotStored) };
        let mut removal = self.get(vault, name)?;
        // Once it's all to go, asking again changes nothing.
        if let Some(step) = removal.pending.iter().find(|s| s.replacement.is_none()) {
            return Ok(Asked::Due(step.due));
        }
        let mut step = Step { replacement: None, ..step };
        if let Some(with) = with {
            let newest = removal.pending.last().and_then(|s| s.replacement.as_deref()).unwrap_or("");
            if with.over != newest {
                return Ok(Asked::Stale);
            }
            if fs::metadata(with.file.path())?.len() != size {
                return Ok(Asked::WrongSize);
            }
            fs::rename(with.file.path(), self.replacement(vault, name, &with.sha256))?;
            step.replacement = Some(with.sha256);
        }
        let due = step.due;
        removal.pending.push(step);
        self.set(vault, name, &removal)?;
        Ok(Asked::Due(due))
    }

    /// Call off what's waiting for `name`, and forget that it was removed: it's wanted.
    /// Returns whether anything was waiting.
    pub fn keep(&self, vault: &str, name: &str) -> io::Result<bool> {
        let Some(_held) = self.lock(vault)? else { return Ok(false) };
        let removal = self.get(vault, name)?;
        self.set(vault, name, &Removal::default())?;
        self.drop_steps(vault, name, &removal.pending);
        Ok(!removal.pending.is_empty())
    }

    /// Call off everything `key` asked for, returning the names. What was asked for
    /// after it goes too, as a replacement is made from the one before.
    pub fn keep_asked_by(&self, vault: &str, key: &str) -> io::Result<Vec<String>> {
        let Some(_held) = self.lock(vault)? else { return Ok(Vec::new()) };
        let mut kept = Vec::new();
        for (name, mut removal) in self.all(vault)? {
            if let Some(at) = removal.pending.iter().position(|s| s.by == key) {
                let gone = removal.pending.split_off(at);
                self.set(vault, &name, &removal)?;
                self.drop_steps(vault, &name, &gone);
                kept.push(name);
            }
        }
        Ok(kept)
    }

    fn drop_steps(&self, vault: &str, name: &str, steps: &[Step]) {
        for sha in steps.iter().filter_map(|s| s.replacement.as_deref()) {
            let _ = fs::remove_file(self.replacement(vault, name, sha));
        }
    }

    /// Every object with something waiting, in name order.
    pub fn pending(&self, vault: &str) -> io::Result<Vec<(String, Removal)>> {
        let mut all = self.all(vault)?;
        all.retain(|(_, r)| !r.pending.is_empty());
        Ok(all)
    }

    /// Bytes of replacements waiting.
    pub fn waiting_bytes(&self, vault: &str) -> io::Result<u64> {
        let mut bytes = 0;
        for (name, removal) in self.pending(vault)? {
            for sha in removal.pending.iter().filter_map(|s| s.replacement.as_deref()) {
                bytes += fs::metadata(self.replacement(vault, &name, sha)).map_or(0, |m| m.len());
            }
        }
        Ok(bytes)
    }

    fn all(&self, vault: &str) -> io::Result<Vec<(String, Removal)>> {
        let entries = match fs::read_dir(self.dir(vault)) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut out = Vec::new();
        for entry in entries {
            let file = entry?.file_name().to_string_lossy().into_owned();
            if let Some(name) = file.strip_suffix(".json") {
                out.push((name.to_string(), self.get(vault, name)?));
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }

    /// Do what's due in `vault` by `now`, telling `done` of each: the object, the step,
    /// and how many bytes went.
    pub fn sweep(
        &self,
        store: &Store,
        vault: &str,
        now: u64,
        mut done: impl FnMut(&str, &Step, u64),
    ) -> io::Result<()> {
        let Some(_held) = self.lock(vault)? else { return Ok(()) };
        for (name, mut removal) in self.pending(vault)? {
            while let Some(step) = removal.pending.first().filter(|s| s.due <= now).cloned() {
                // Cut short before it's written down, each is done again: harmless.
                let went = match &step.replacement {
                    None => store.delete(vault, Kind::Object, &name)?.unwrap_or(0),
                    Some(sha) => {
                        store.replace(vault, &name, &self.replacement(vault, &name, sha))?;
                        0
                    }
                };
                removal.pending.remove(0);
                removal.removed = Some(Removed { at: now, replaced: step.replacement.is_some() });
                self.set(vault, &name, &removal)?;
                done(&name, &step, went);
            }
        }
        Ok(())
    }
}
