//! What an app may see and change, as filters in the query language.
//!
//! An app may read and write the documents it created, plus whatever its grants
//! ([`protocol::perm`]) cover. [`Scope`] turns that into filters: a query from the
//! app runs with its read filter ANDed in (so it never even sees what it can't
//! read), and a write is checked against the write or create filter both before
//! it applies and, inside its transaction, after ([`crate::Store::guarded`]), so a
//! write can't move a document out of the app's reach or into another's.
//!
//! The documents an app created are matched with `$createdBy`, which compares the
//! creator the store recorded, not anything in the document's data. For one of the
//! system's apps that's also its id from before the rename to Moxon
//! ([`protocol::renamed`]), and never the other way round: an app with an old id has
//! no hold on what the new one made. An app may
//! also read its own `App` document (the installer made it), which is how
//! app-host, running as the app, finds the app's code.

use protocol::db::Query;
use protocol::perm::{Access, AppGrants, DataRule};
use serde_json::{Map, Value, json};

use crate::query::MAX_ID_LIST;

/// One app's view of the database.
#[derive(Debug, Clone, PartialEq)]
pub struct Scope {
    pub app: String,
    pub grants: AppGrants,
}

impl Scope {
    pub fn new(app: impl Into<String>, grants: AppGrants) -> Scope {
        Scope { app: app.into(), grants }
    }

    /// Whether the app holds capability `name`.
    pub fn has(&self, name: &str) -> bool {
        self.grants.has(name)
    }

    /// Whether `who`, the recorded maker of a document or a change, is the app: by its
    /// id, or by the one it had before it was renamed.
    pub fn made_by(&self, who: &str) -> bool {
        who == self.app || protocol::renamed::before(&self.app).as_deref() == Some(who)
    }

    /// The documents of `doc_type` the app may read: its own, and those a read
    /// or write grant covers.
    pub fn read(&self, doc_type: &str) -> Map<String, Value> {
        let mut f =
            self.own_or(doc_type, |r| r.access.contains(&Access::Read) || r.access.contains(&Access::Write));
        if doc_type == "App" && !f.is_empty() {
            f = one_of(vec![Value::Object(f), json!({"id": self.app})]);
        }
        f
    }

    /// The documents of `doc_type` the app may change or delete.
    pub fn write(&self, doc_type: &str) -> Map<String, Value> {
        self.own_or(doc_type, |r| r.access.contains(&Access::Write))
    }

    /// What a document of `doc_type` the app creates must match, or `None` if
    /// it may not create any.
    pub fn create(&self, doc_type: &str) -> Option<Map<String, Value>> {
        let filters: Vec<Value> = self
            .rules(doc_type, |r| r.access.contains(&Access::Create))
            .map(|r| Value::Object(r.filter.clone()))
            .collect();
        if filters.is_empty() {
            return None;
        }
        Some(one_of(filters))
    }

    /// `q`, limited to what the app may read.
    pub fn query(&self, q: &Query) -> Query {
        Query { filter: both(&q.filter, self.read(&q.doc_type)), ..q.clone() }
    }

    fn rules<'a>(
        &'a self,
        doc_type: &'a str,
        want: impl Fn(&DataRule) -> bool + 'a,
    ) -> impl Iterator<Item = &'a DataRule> + 'a {
        self.grants
            .data
            .iter()
            .filter(move |r| (r.doc_type == doc_type || r.doc_type == protocol::perm::ALL_TYPES) && want(r))
    }

    /// The app's own documents, and those the rules `want` picks cover. Rules for
    /// one document each (one for every document opened in the app) become `$id`
    /// lists, since a filter may hold only so many terms and a list is one.
    fn own_or(&self, doc_type: &str, want: impl Fn(&DataRule) -> bool) -> Map<String, Value> {
        let mut any = vec![json!({"$createdBy": self.app})];
        any.extend(protocol::renamed::before(&self.app).map(|old| json!({"$createdBy": old})));
        let mut ids = Vec::new();
        for r in self.rules(doc_type, want) {
            match r.one_document() {
                Some(id) => ids.push(id),
                None => any.push(Value::Object(r.filter.clone())),
            }
        }
        any.extend(ids.chunks(MAX_ID_LIST).map(|ids| json!({"$id": ids})));
        one_of(any)
    }
}

/// A filter matching any of `filters`; an empty filter among them matches all.
fn one_of(filters: Vec<Value>) -> Map<String, Value> {
    if filters.iter().any(|f| f.as_object().is_some_and(Map::is_empty)) {
        return Map::new();
    }
    match <[Value; 1]>::try_from(filters) {
        Ok([Value::Object(only)]) => only,
        Ok([other]) => Map::from_iter([("$or".to_owned(), Value::Array(vec![other]))]),
        Err(filters) => Map::from_iter([("$or".to_owned(), Value::Array(filters))]),
    }
}

/// A filter matching both `a` and `b`.
pub fn both(a: &Map<String, Value>, b: Map<String, Value>) -> Map<String, Value> {
    match (a.is_empty(), b.is_empty()) {
        (true, _) => b,
        (_, true) => a.clone(),
        _ => Map::from_iter([(
            "$and".to_owned(),
            Value::Array(vec![Value::Object(a.clone()), Value::Object(b)]),
        )]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(rules: Vec<DataRule>) -> Scope {
        Scope::new("org.x.app", AppGrants { data: rules, capabilities: Vec::new() })
    }

    fn rule(doc_type: &str, access: &[Access], filter: Value) -> DataRule {
        DataRule {
            doc_type: doc_type.into(),
            access: access.to_vec(),
            filter: filter.as_object().unwrap().clone(),
        }
    }

    #[test]
    fn without_grants_an_app_sees_only_its_own_documents_and_creates_none() {
        let s = scope(Vec::new());
        assert_eq!(Value::Object(s.read("Note")), json!({"$createdBy": "org.x.app"}));
        assert_eq!(Value::Object(s.write("Note")), json!({"$createdBy": "org.x.app"}));
        assert_eq!(s.create("Note"), None);
        assert_eq!(
            Value::Object(s.read("App")),
            json!({"$or": [{"$createdBy": "org.x.app"}, {"id": "org.x.app"}]}),
            "its own App document, to find its code"
        );
        assert_eq!(Value::Object(s.write("App")), json!({"$createdBy": "org.x.app"}), "but not change it");
    }

    #[test]
    fn a_renamed_app_keeps_what_it_made_and_its_old_id_gets_nothing_new() {
        let scope = |app: &str| Scope::new(app, AppGrants::default());
        let new = scope("org.moxon-os.draw");
        let both = json!({"$or": [{"$createdBy": "org.moxon-os.draw"}, {"$createdBy": "org.idealos.draw"}]});
        assert_eq!((Value::Object(new.read("Note")), Value::Object(new.write("Note"))), (both.clone(), both));
        assert!(new.made_by("org.moxon-os.draw") && new.made_by("org.idealos.draw"));
        assert!(!new.made_by("org.idealos.mail"));
        let old = scope("org.idealos.draw");
        assert_eq!(Value::Object(old.read("Note")), json!({"$createdBy": "org.idealos.draw"}));
        assert!(!old.made_by("org.moxon-os.draw"));
    }

    #[test]
    fn grants_of_one_document_each_are_one_term() {
        let mut rules = vec![rule("Image", &[Access::Read], json!({"album": "Family"}))];
        rules.extend((0..3).map(|n| rule("Image", &[Access::Read], json!({"$id": format!("d{n}")}))));
        rules.push(rule("Image", &[Access::Read], json!({"$id": "d9", "album": "Work"})));
        rules.push(rule("Note", &[Access::Read], json!({"$id": "n1"})));
        let s = scope(rules);
        assert_eq!(
            Value::Object(s.read("Image")),
            json!({"$or": [
                {"$createdBy": "org.x.app"},
                {"album": "Family"},
                {"$id": "d9", "album": "Work"},
                {"$id": ["d0", "d1", "d2"]}
            ]}),
            "a filter that asks for more than the id stays as it is"
        );
        assert_eq!(Value::Object(s.write("Image")), json!({"$createdBy": "org.x.app"}));

        // More than a filter's 256 terms, and than one list holds.
        let many =
            (0..MAX_ID_LIST + 1).map(|n| rule("Image", &[Access::Read], json!({"$id": format!("d{n}")})));
        let q = scope(many.collect()).query(&Query::all("Image"));
        assert_eq!(q.filter["$or"].as_array().unwrap().len(), 3);
        crate::query::compile(&q).unwrap();
    }

    #[test]
    fn grants_widen_by_type_and_filter() {
        let s = scope(vec![
            rule("Image", &[Access::Read], json!({"album": "Family"})),
            rule("Note", &[Access::Write, Access::Create], json!({})),
        ]);
        assert_eq!(
            Value::Object(s.read("Image")),
            json!({"$or": [{"$createdBy": "org.x.app"}, {"album": "Family"}]})
        );
        assert_eq!(Value::Object(s.write("Image")), json!({"$createdBy": "org.x.app"}), "read isn't write");
        assert_eq!(Value::Object(s.read("Note")), json!({}), "write covers reading, and {{}} is everything");
        assert_eq!(s.create("Note"), Some(Map::new()));
        assert_eq!(s.create("Image"), None);
        let all = scope(vec![rule("*", &[Access::Read], json!({}))]);
        assert_eq!(Value::Object(all.read("Anything")), json!({}), "* covers every type");
        assert_eq!(Value::Object(all.write("Anything")), json!({"$createdBy": "org.x.app"}));
        let q =
            s.query(&Query { filter: json!({"x": 1}).as_object().unwrap().clone(), ..Query::all("Image") });
        assert_eq!(
            Value::Object(q.filter),
            json!({"$and": [{"x": 1}, {"$or": [{"$createdBy": "org.x.app"}, {"album": "Family"}]}]})
        );
    }
}
