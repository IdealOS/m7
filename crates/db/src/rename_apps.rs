//! Copying what documents keep under the system apps' old ids to their new ones
//! (#1596; see [`protocol::renamed`]).
//!
//! - `Setting`s whose key starts with an old id, the newest `StyleSheet` for one and
//!   each `Widget` of one are copied to the new id.
//! - Shortcuts that hold in one app, in keymaps and devices' settings, get the new id
//!   beside the old one, in the same document.
//!
//! The old ones stay as they are, for the system before this one, which an update can
//! go back to. Each is marked with [`MARK`], so that it's converted once: without
//! that, a widget the user took off the desktop would be back at the next start.
//! There's no mark for the whole database, so documents from a backup made before
//! this are converted when they're restored.
//!
//! It's one transaction and one change set: all of it happens, or none.

use protocol::db::Query;
use protocol::renamed;
use protocol::scene::{STYLE_SHEET_TYPE, WIDGET_TYPE};

use super::*;

/// The field of an old document that says it was converted.
pub const MARK: &str = "renamed";

/// What a conversion did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RenamedApps {
    /// Documents copied to a new id.
    pub copied: usize,
    /// Settings whose shortcuts got the new id beside the old.
    pub shortcuts: usize,
}

/// What to do about one old document.
struct Step {
    id: String,
    /// Changes to it besides the mark.
    patch: Map<String, Value>,
    /// The document to make from it: its type and data.
    copy: Option<(&'static str, Map<String, Value>)>,
}

impl Store {
    /// Convert the documents that name a system app by its old id, those that
    /// weren't yet. With none, nothing is written.
    pub fn rename_apps(&mut self) -> Result<RenamedApps> {
        let mut steps = Vec::new();
        self.settings_to_rename(&mut steps)?;
        self.sheets_to_rename(&mut steps)?;
        self.widgets_to_rename(&mut steps)?;
        let mut done = RenamedApps::default();
        if steps.is_empty() {
            return Ok(done);
        }
        let mut copies = Vec::new();
        for s in &steps {
            if let Some((doc_type, data)) = &s.copy {
                copies.push((*doc_type, self.new_doc(doc_type, data)?));
            }
        }
        let peer = self.peer;
        let tx = write_tx(&mut self.conn)?;
        let now = now_ms();
        let set = change_set(&tx, now, renamed::ORIGIN, None)?;
        for (doc_type, doc) in &copies {
            insert(&tx, doc_type, doc, now, renamed::ORIGIN, set, None)?;
            done.copied += 1;
        }
        for mut s in steps {
            done.shortcuts += usize::from(!s.patch.is_empty());
            s.patch.insert(MARK.into(), true.into());
            patch_in(&tx, peer, &s.id, &s.patch, None, |_, _| Ok(set))?;
        }
        tx.commit()?;
        Ok(done)
    }

    /// Every live document of a type, oldest first, that isn't marked.
    fn unmarked(&self, doc_type: &str) -> Result<Vec<Doc>> {
        let mut all = Vec::new();
        loop {
            let q = Query { limit: Some(PAGE), offset: Some(all.len() as u32), ..Query::all(doc_type) };
            let page = self.query(&q)?;
            let last = page.len() < PAGE as usize;
            all.extend(page);
            if last {
                break;
            }
        }
        all.retain(|d| !d.data.contains_key(MARK));
        Ok(all)
    }

    fn there(&self, doc_type: &str, field: &str, value: &str) -> Result<bool> {
        let filter = Map::from_iter([(field.to_owned(), Value::from(value))]);
        Ok(self.count(&Query { filter, ..Query::all(doc_type) })? > 0)
    }

    fn settings_to_rename(&self, steps: &mut Vec<Step>) -> Result<()> {
        let mut taken = Vec::new();
        for d in self.unmarked("Setting")? {
            let Some(key) = d.data.get("key").and_then(Value::as_str) else { continue };
            if let Some(new) = renamed::key(key) {
                // Of two with one key, the apps read the oldest.
                let copy = if taken.contains(&new) || self.there("Setting", "key", &new)? {
                    None
                } else {
                    Some(("Setting", with(&d.data, "key", &new)))
                };
                taken.push(new);
                steps.push(Step { id: d.id, patch: Map::new(), copy });
            } else if SHORTCUTS.iter().any(|p| key.starts_with(p)) {
                let mut value = d.data.get("value").cloned().unwrap_or_default();
                if add_targets(&mut value) {
                    let patch = Map::from_iter([("value".to_owned(), value)]);
                    steps.push(Step { id: d.id, patch, copy: None });
                }
            }
        }
        Ok(())
    }

    fn sheets_to_rename(&self, steps: &mut Vec<Step>) -> Result<()> {
        let mut taken = Vec::new();
        let mut sheets = self.unmarked(STYLE_SHEET_TYPE)?;
        // The compositor goes by the one changed last.
        sheets.sort_by_key(|d| std::cmp::Reverse(d.updated));
        for d in sheets {
            let target = d.data.get("target").and_then(Value::as_str);
            let Some(new) = target.and_then(renamed::target) else { continue };
            let copy = if taken.contains(&new) || self.there(STYLE_SHEET_TYPE, "target", &new)? {
                None
            } else {
                Some((STYLE_SHEET_TYPE, with(&d.data, "target", &new)))
            };
            taken.push(new);
            steps.push(Step { id: d.id, patch: Map::new(), copy });
        }
        Ok(())
    }

    fn widgets_to_rename(&self, steps: &mut Vec<Step>) -> Result<()> {
        for d in self.unmarked(WIDGET_TYPE)? {
            let app = d.data.get("app").and_then(Value::as_str);
            let Some(new) = app.and_then(renamed::app) else { continue };
            let copy = Some((WIDGET_TYPE, with(&d.data, "app", &new)));
            steps.push(Step { id: d.id, patch: Map::new(), copy });
        }
        Ok(())
    }
}

/// Most documents a query gives at once.
const PAGE: u32 = 1000;

/// The starts of the keys of settings that hold shortcuts: keymaps, and what the
/// buttons of a device do.
const SHORTCUTS: [&str; 2] = ["input.keymaps/", "input.devices/"];

fn with(data: &Map<String, Value>, field: &str, value: &str) -> Map<String, Value> {
    let mut data = data.clone();
    data.insert(field.into(), value.into());
    data
}

/// In every object in `value` with a field `app:<old id>`, add one for the new id
/// with the same value, unless it's there. Whether any was added.
fn add_targets(value: &mut Value) -> bool {
    match value {
        Value::Object(map) => {
            let mut any = map.values_mut().fold(false, |any, v| add_targets(v) | any);
            let old: Vec<(String, Value)> =
                map.iter().filter_map(|(k, v)| Some((renamed::target(k)?, v.clone()))).collect();
            for (new, v) in old {
                if !map.contains_key(&new) {
                    map.insert(new, v);
                    any = true;
                }
            }
            any
        }
        Value::Array(all) => all.iter_mut().fold(false, |any, v| add_targets(v) | any),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().expect("an object").clone()
    }

    fn make(s: &mut Store, doc_type: &str, data: Value) -> String {
        s.create(doc_type, &obj(data), "someone").unwrap().id
    }

    /// The live documents of `doc_type` that aren't an old one converted.
    fn left(s: &Store, doc_type: &str) -> Vec<Value> {
        s.unmarked(doc_type).unwrap().into_iter().map(|d| Value::Object(d.data)).collect()
    }

    /// A database from before, and the ids of its widgets.
    fn before() -> (Store, Vec<String>) {
        let mut s = Store::open_in_memory().unwrap();
        make(&mut s, "Setting", json!({"key": "org.idealos.editor.windows", "value": [{"doc": "d1"}]}));
        make(&mut s, "Setting", json!({"key": "org.idealos.editor.windows", "value": "a second one"}));
        make(&mut s, "Setting", json!({"key": "mail.sidebar", "value": 200}));
        make(&mut s, "Setting", json!({"key": "org.idealos.mine.x", "value": 1}));
        let keys = json!({"global": {"Mod+J": "undo"}, "app:org.idealos.mail": {"Mod+E": "mail.reply", "Mod+W": false}});
        make(
            &mut s,
            "Setting",
            json!({"key": "input.keymaps/Mine", "value": {"mod_key": "alt", "keys": keys}}),
        );
        let pad = json!({"pad": {"Base": {"app:org.idealos.photos": {"183": "maximize-window"}}}});
        make(&mut s, "Setting", json!({"key": "input.devices/pad", "value": pad}));
        let first = make(&mut s, "StyleSheet", json!({"target": "app:org.idealos.notes", "css": "old {}"}));
        make(&mut s, "StyleSheet", json!({"target": "system", "css": "a {}"}));
        make(&mut s, "StyleSheet", json!({"target": "app:org.idealos.notes", "css": "older {}"}));
        s.connection()
            .execute("UPDATE documents SET updated = updated + 60000 WHERE id = ?1", [&first])
            .unwrap();
        let widget = |kind: &str| json!({"app": "org.idealos.widgets", "kind": kind, "x": 40, "y": 60, "settings": {"n": 1}});
        let widgets = ["news", "stats"].map(|k| make(&mut s, "Widget", widget(k)));
        make(&mut s, "Widget", json!({"app": "org.example.w", "kind": "news", "x": 1, "y": 1}));
        (s, widgets.into())
    }

    #[test]
    fn what_is_kept_under_an_old_id_is_copied_and_the_old_left_for_going_back() {
        let (mut s, widgets) = before();
        assert_eq!(s.rename_apps().unwrap(), RenamedApps { copied: 4, shortcuts: 2 });
        assert_eq!(
            left(&s, "Setting"),
            [
                json!({"key": "mail.sidebar", "value": 200}),
                json!({"key": "org.idealos.mine.x", "value": 1}),
                json!({"key": "org.moxon-os.editor.windows", "value": [{"doc": "d1"}]}),
            ],
            "the one the Editor read, once"
        );
        let find = |key: &str| {
            let q = Query { filter: obj(json!({"key": key})), ..Query::all("Setting") };
            s.query(&q).unwrap().remove(0).data["value"].clone()
        };
        let keys = &find("input.keymaps/Mine")["keys"];
        let mail = json!({"Mod+E": "mail.reply", "Mod+W": false});
        assert_eq!((&keys["app:org.idealos.mail"], &keys["app:org.moxon-os.mail"]), (&mail, &mail));
        assert_eq!(keys["global"], json!({"Mod+J": "undo"}));
        let base = &find("input.devices/pad")["pad"]["Base"];
        assert_eq!(base["app:org.moxon-os.photos"], json!({"183": "maximize-window"}));
        assert_eq!(
            left(&s, "StyleSheet"),
            [
                json!({"target": "system", "css": "a {}"}),
                json!({"target": "app:org.moxon-os.notes", "css": "old {}"})
            ],
            "the one that applied: the one changed last"
        );
        let new = |kind: &str| json!({"app": "org.moxon-os.widgets", "kind": kind, "x": 40, "y": 60, "settings": {"n": 1}});
        let other = json!({"app": "org.example.w", "kind": "news", "x": 1, "y": 1});
        assert_eq!(left(&s, "Widget"), [other, new("news"), new("stats")]);
        let old = s.get(&widgets[0]).unwrap().data;
        assert_eq!((&old["app"], &old["x"]), (&json!("org.idealos.widgets"), &json!(40)), "as it was");
        let sets = s.change_sets(2).unwrap();
        assert_eq!(
            (sets[0].origin.as_str(), sets[1].origin.as_str()),
            (renamed::ORIGIN, "someone"),
            "one change set"
        );
    }

    #[test]
    fn a_second_time_nothing_changes_and_what_the_user_took_away_stays_away() {
        let (mut s, _) = before();
        s.rename_apps().unwrap();
        for doc_type in ["Setting", "StyleSheet", "Widget"] {
            let q = Query::all(doc_type);
            for d in s.query(&q).unwrap() {
                let named = d.data.values().any(|v| v.as_str().is_some_and(|v| v.contains("org.moxon-os.")));
                if named {
                    s.delete(&d.id, "someone").unwrap();
                }
            }
        }
        let newest = s.newest_change_set().unwrap();
        assert_eq!(s.rename_apps().unwrap(), RenamedApps::default());
        assert_eq!(s.newest_change_set().unwrap(), newest, "nothing written");
    }

    #[test]
    fn what_is_there_under_the_new_id_wins() {
        let mut s = Store::open_in_memory().unwrap();
        make(&mut s, "Setting", json!({"key": "org.moxon-os.editor.windows", "value": "new"}));
        make(&mut s, "Setting", json!({"key": "org.idealos.editor.windows", "value": "old"}));
        make(&mut s, "StyleSheet", json!({"target": "app:org.moxon-os.notes", "css": "new {}"}));
        make(&mut s, "StyleSheet", json!({"target": "app:org.idealos.notes", "css": "old {}"}));
        assert_eq!(s.rename_apps().unwrap().copied, 0);
        assert_eq!(left(&s, "Setting"), [json!({"key": "org.moxon-os.editor.windows", "value": "new"})]);
        assert_eq!(left(&s, "StyleSheet"), [json!({"target": "app:org.moxon-os.notes", "css": "new {}"})]);
    }

    #[test]
    fn if_one_document_can_not_be_converted_none_is() {
        let (mut s, _) = before();
        s.connection()
            .execute_batch(
                "CREATE TEMP TRIGGER stop BEFORE UPDATE ON doc_json WHEN NEW.type = 'Widget'
                 BEGIN SELECT RAISE(ABORT, 'power cut'); END",
            )
            .unwrap();
        let (sets, settings) = (s.newest_change_set().unwrap(), left(&s, "Setting"));
        s.rename_apps().unwrap_err();
        assert_eq!((s.newest_change_set().unwrap(), left(&s, "Setting")), (sets, settings));
        s.connection().execute_batch("DROP TRIGGER stop").unwrap();
        assert_eq!(s.rename_apps().unwrap().copied, 4);
    }
}
