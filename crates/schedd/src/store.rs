//! The wakeups, without the bus: what's set, what's due and waiting for its
//! app, and the file they're kept in.
//!
//! Every change is written to the file at once (a new file renamed over the
//! old, so a crash leaves one or the other), since there are few wakeups and
//! they change rarely: an alarm set, a timer started.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

use protocol::renamed;
use protocol::sched::{KEEP_DUE_MS, MAX_KEY, MAX_NOTE, MAX_WAKEUPS, Wakeup};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Why a `set` was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    BadKey,
    NoteTooBig,
    TooMany,
}

impl Refused {
    pub fn message(&self) -> String {
        match self {
            Refused::BadKey => format!("a wakeup's key is 1 to {MAX_KEY} bytes"),
            Refused::NoteTooBig => format!("a wakeup's note is at most {MAX_NOTE} bytes of JSON"),
            Refused::TooMany => format!("an app may have at most {MAX_WAKEUPS} wakeups set"),
        }
    }
}

/// One app's wakeups.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
struct AppWakeups {
    /// Not yet due, by key.
    #[serde(default)]
    set: BTreeMap<String, Kept>,
    /// Due and not yet sent to the app, in the order they came due.
    #[serde(default)]
    due: Vec<Due>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Kept {
    at: i64,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    note: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Due {
    key: String,
    at: i64,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    note: Value,
    /// When schedd found it due, which is later than `at` if the device was off.
    came_due: i64,
}

/// What's kept in the file.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    apps: BTreeMap<String, AppWakeups>,
    /// The apps whose wakeups were copied to a new id, by their old one (see
    /// [`Store::rename_apps`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    renamed: BTreeSet<String>,
}

/// Every app's wakeups, and where they're kept (none in tests).
#[derive(Debug, Default)]
pub struct Store {
    saved: Saved,
    file: Option<PathBuf>,
    /// The wakeups kept under the system apps' old ids, which never come due here.
    old: BTreeMap<String, AppWakeups>,
}

impl Store {
    /// The wakeups kept in `file`, or none if it doesn't exist yet. A file
    /// that can't be read is set aside (as `.bad`) rather than lost.
    pub fn load(file: &Path) -> Store {
        let saved = match std::fs::read(file) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(s) => s,
                Err(e) => {
                    log::warn!("schedd: {} isn't readable ({e}); starting with no wakeups", file.display());
                    let _ = std::fs::rename(file, file.with_extension("bad"));
                    Saved::default()
                }
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => Saved::default(),
            Err(e) => {
                log::warn!("schedd: can't read {}: {e}; starting with no wakeups", file.display());
                Saved::default()
            }
        };
        Store { saved, file: Some(file.to_owned()), old: BTreeMap::new() }
    }

    /// Copy the wakeups the system's own apps set under their old ids to their new ones
    /// (#1596), once each, unless the new one has some. The old ones are only kept in
    /// the file, for the system before this one: if an update goes back to it, an alarm
    /// still rings.
    pub fn rename_apps(&mut self) {
        let old: Vec<(String, String)> =
            renamed::apps().filter(|(old, _)| self.saved.apps.contains_key(old)).collect();
        for (old, new) in &old {
            let wakeups = self.saved.apps.remove(old).expect("just found");
            if self.saved.renamed.insert(old.clone()) {
                self.saved.apps.entry(new.clone()).or_insert_with(|| wakeups.clone());
            }
            self.old.insert(old.clone(), wakeups);
        }
        if !old.is_empty() {
            self.save();
        }
    }

    /// No wakeups, kept nowhere.
    pub fn in_memory() -> Store {
        Store::default()
    }

    fn save(&self) {
        let Some(file) = &self.file else { return };
        let tmp = file.with_extension("tmp");
        let mut all = self.saved.clone();
        all.apps.extend(self.old.clone());
        let bytes = serde_json::to_vec_pretty(&all).expect("serializes");
        let written = std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, file));
        if let Err(e) = written {
            log::error!("schedd: can't save wakeups to {}: {e}", file.display());
        }
    }

    /// Set `app`'s wakeup `key` for `at`, replacing one with that key.
    pub fn set(&mut self, app: &str, key: &str, at: i64, note: Value) -> Result<(), Refused> {
        if key.is_empty() || key.len() > MAX_KEY {
            return Err(Refused::BadKey);
        }
        if serde_json::to_vec(&note).map_or(true, |b| b.len() > MAX_NOTE) {
            return Err(Refused::NoteTooBig);
        }
        let w = self.saved.apps.entry(app.to_owned()).or_default();
        if !w.set.contains_key(key) && w.set.len() >= MAX_WAKEUPS {
            return Err(Refused::TooMany);
        }
        // Set again before the app collected it: it's no longer due.
        w.due.retain(|d| d.key != key);
        w.set.insert(key.to_owned(), Kept { at, note });
        self.save();
        Ok(())
    }

    /// Cancel `app`'s wakeup `key`, set or due. Whether there was one.
    pub fn cancel(&mut self, app: &str, key: &str) -> bool {
        let Some(w) = self.saved.apps.get_mut(app) else { return false };
        let before = w.set.len() + w.due.len();
        w.set.remove(key);
        w.due.retain(|d| d.key != key);
        let had = w.set.len() + w.due.len() != before;
        if had {
            self.tidy(app);
            self.save();
        }
        had
    }

    /// `app`'s wakeups not yet due (every app's, each with its app, if
    /// `app` is None), soonest first.
    pub fn list(&self, app: Option<&str>) -> Vec<Wakeup> {
        let mut out: Vec<Wakeup> = self
            .saved
            .apps
            .iter()
            .filter(|(a, _)| app.is_none_or(|want| want == a.as_str()))
            .flat_map(|(a, w)| {
                w.set.iter().map(move |(key, k)| Wakeup {
                    key: key.clone(),
                    at: k.at,
                    note: k.note.clone(),
                    app: app.is_none().then(|| a.clone()),
                })
            })
            .collect();
        out.sort_by(|x, y| x.at.cmp(&y.at).then_with(|| x.key.cmp(&y.key)));
        out
    }

    /// When the next set wakeup comes due, if any is set.
    pub fn next_at(&self) -> Option<i64> {
        self.saved.apps.values().flat_map(|w| w.set.values().map(|k| k.at)).min()
    }

    /// Move every wakeup due by `now` to its app's due list, and drop due
    /// wakeups no app collected within [`KEEP_DUE_MS`]. The apps that have
    /// wakeups waiting for them.
    pub fn come_due(&mut self, now: i64) -> Vec<String> {
        let mut changed = false;
        for w in self.saved.apps.values_mut() {
            let keys: Vec<String> =
                w.set.iter().filter(|(_, k)| k.at <= now).map(|(key, _)| key.clone()).collect();
            for key in keys {
                let k = w.set.remove(&key).expect("just found");
                w.due.push(Due { key, at: k.at, note: k.note, came_due: now });
                changed = true;
            }
            let before = w.due.len();
            w.due.retain(|d| now - d.came_due < KEEP_DUE_MS);
            if w.due.len() != before {
                log::warn!("schedd: dropped {} wakeups their app never collected", before - w.due.len());
                changed = true;
            }
        }
        let apps: Vec<String> = self.saved.apps.keys().cloned().collect();
        for app in &apps {
            self.tidy(app);
        }
        if changed {
            self.save();
        }
        self.waiting()
    }

    /// The apps with due wakeups waiting for them.
    pub fn waiting(&self) -> Vec<String> {
        self.saved.apps.iter().filter(|(_, w)| !w.due.is_empty()).map(|(a, _)| a.clone()).collect()
    }

    /// Take `app`'s due wakeups, to send it, oldest first.
    pub fn take_due(&mut self, app: &str) -> Vec<Wakeup> {
        let Some(w) = self.saved.apps.get_mut(app) else { return Vec::new() };
        if w.due.is_empty() {
            return Vec::new();
        }
        let due = std::mem::take(&mut w.due);
        self.tidy(app);
        self.save();
        due.into_iter().map(|d| Wakeup { key: d.key, at: d.at, note: d.note, app: None }).collect()
    }

    /// Put wakeups that couldn't be sent back at the front of `app`'s due list.
    pub fn put_back(&mut self, app: &str, wakeups: Vec<Wakeup>, now: i64) {
        if wakeups.is_empty() {
            return;
        }
        let w = self.saved.apps.entry(app.to_owned()).or_default();
        let mut back: Vec<Due> =
            wakeups.into_iter().map(|x| Due { key: x.key, at: x.at, note: x.note, came_due: now }).collect();
        back.append(&mut w.due);
        w.due = back;
        self.save();
    }

    /// Forget an app with nothing set or due.
    fn tidy(&mut self, app: &str) {
        if self.saved.apps.get(app).is_some_and(|w| w.set.is_empty() && w.due.is_empty()) {
            self.saved.apps.remove(app);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn set_replaces_and_lists_soonest_first() {
        let mut s = Store::in_memory();
        s.set("a", "late", 300, Value::Null).unwrap();
        s.set("a", "soon", 100, json!({"label": "Wake"})).unwrap();
        s.set("b", "other", 50, Value::Null).unwrap();
        s.set("a", "late", 200, Value::Null).unwrap();
        let keys: Vec<_> = s.list(Some("a")).into_iter().map(|w| (w.key, w.at)).collect();
        assert_eq!(keys, [("soon".to_owned(), 100), ("late".to_owned(), 200)]);
        assert_eq!(s.list(Some("a"))[0].note, json!({"label": "Wake"}));
        assert_eq!(s.list(Some("a"))[0].app, None);
        let all: Vec<_> = s.list(None).into_iter().map(|w| w.app.unwrap()).collect();
        assert_eq!(all, ["b", "a", "a"]);
        assert_eq!(s.next_at(), Some(50));
    }

    #[test]
    fn refuses_bad_keys_big_notes_and_too_many() {
        let mut s = Store::in_memory();
        assert_eq!(s.set("a", "", 1, Value::Null), Err(Refused::BadKey));
        assert_eq!(s.set("a", &"k".repeat(MAX_KEY + 1), 1, Value::Null), Err(Refused::BadKey));
        assert_eq!(s.set("a", "k", 1, json!("x".repeat(MAX_NOTE))), Err(Refused::NoteTooBig));
        for i in 0..MAX_WAKEUPS {
            s.set("a", &format!("k{i}"), 1, Value::Null).unwrap();
        }
        assert_eq!(s.set("a", "one more", 1, Value::Null), Err(Refused::TooMany));
        // Moving one that's set is fine, and another app has its own room.
        s.set("a", "k0", 2, Value::Null).unwrap();
        s.set("b", "k", 2, Value::Null).unwrap();
    }

    #[test]
    fn due_wakeups_wait_for_their_app_then_go() {
        let mut s = Store::in_memory();
        s.set("a", "x", 100, json!(1)).unwrap();
        s.set("a", "y", 150, Value::Null).unwrap();
        s.set("b", "z", 500, Value::Null).unwrap();
        assert!(s.come_due(99).is_empty());
        assert_eq!(s.come_due(160), ["a"]);
        assert_eq!(s.next_at(), Some(500));
        assert!(s.list(Some("a")).is_empty(), "due ones aren't listed");
        let due = s.take_due("a");
        assert_eq!(due.iter().map(|w| (w.key.as_str(), w.at)).collect::<Vec<_>>(), [("x", 100), ("y", 150)]);
        assert_eq!(due[0].note, json!(1));
        assert!(s.take_due("a").is_empty());
        assert!(s.waiting().is_empty());
    }

    #[test]
    fn setting_or_cancelling_a_due_wakeup_takes_it_back() {
        let mut s = Store::in_memory();
        s.set("a", "x", 100, Value::Null).unwrap();
        s.set("a", "y", 100, Value::Null).unwrap();
        s.come_due(100);
        assert!(s.cancel("a", "x"));
        assert!(!s.cancel("a", "x"));
        s.set("a", "y", 900, Value::Null).unwrap();
        assert!(s.take_due("a").is_empty());
        assert_eq!(s.next_at(), Some(900));
    }

    #[test]
    fn unsent_wakeups_go_back_first_and_old_ones_drop() {
        let mut s = Store::in_memory();
        s.set("a", "x", 100, Value::Null).unwrap();
        s.come_due(100);
        let taken = s.take_due("a");
        s.set("a", "y", 200, Value::Null).unwrap();
        s.come_due(200);
        s.put_back("a", taken, 210);
        let keys: Vec<_> = s.take_due("a").into_iter().map(|w| w.key).collect();
        assert_eq!(keys, ["x", "y"]);

        s.set("a", "z", 300, Value::Null).unwrap();
        assert_eq!(s.come_due(300), ["a"]);
        assert!(s.come_due(300 + KEEP_DUE_MS).is_empty(), "never collected");
    }

    #[test]
    fn a_renamed_apps_wakeups_come_due_once_and_stay_for_going_back() {
        let dir = std::env::temp_dir().join(format!("schedd-renamed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("wakeups.json");
        let (old, new) = ("org.idealos.clock", "org.moxon-os.clock");
        let mut before = Store::load(&file);
        before.set(old, "alarm:1", 100, json!({"n": 1})).unwrap();
        before.set("org.idealos.mine", "x", 500, Value::Null).unwrap();

        let start = || {
            let mut s = Store::load(&file);
            s.rename_apps();
            s
        };
        let mut s = start();
        assert_eq!(s.list(Some(new)), before.list(Some(old)));
        assert!(s.list(Some(old)).is_empty());
        assert_eq!(s.come_due(100), [new], "not the old one too");
        assert_eq!(s.take_due(new).len(), 1);

        let mut again = start();
        assert!(again.come_due(200).is_empty(), "it rang; it isn't copied again");
        assert_eq!(again.list(None).len(), 1, "another's, which wasn't renamed");
        // The system before this one reads the file as it is.
        assert_eq!(Store::load(&file).list(Some(old)), before.list(Some(old)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keeps_them_in_a_file() {
        let dir = std::env::temp_dir().join(format!("schedd-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("wakeups.json");
        let mut s = Store::load(&file);
        s.set("a", "x", 100, json!({"n": 1})).unwrap();
        s.set("a", "y", 50, Value::Null).unwrap();
        s.come_due(60);
        let again = Store::load(&file);
        assert_eq!(again.list(Some("a")), s.list(Some("a")));
        assert_eq!(again.waiting(), ["a"]);

        std::fs::write(&file, "not json").unwrap();
        assert!(Store::load(&file).list(None).is_empty());
        assert!(dir.join("wakeups.bad").exists(), "set aside, not lost");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
