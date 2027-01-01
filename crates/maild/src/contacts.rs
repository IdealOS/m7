//! Keeping the account's contacts in sync as `Contact` documents, both ways.
//!
//! **From Google**: the first sync reads every contact; after that, People's
//! sync token gives only what changed (deletions too). An expired token means
//! reading them all again, deleting documents for contacts Google no longer has.
//! Where it got to is in `MailAccount.contacts` (`syncToken`, `count`, `synced`,
//! `error`), with the fields that were read (`fields`): once maild reads more of
//! them, it reads every contact again, as Google asks.
//!
//! **Photos**: a contact's `photoUrl` is where Google has its photo, and
//! [`Contacts::fetch_photos`] fetches it, after a sync and apart from it, the
//! safe way ([`crate::pictures`]), as `photo`. One whose address changes is
//! fetched again.
//!
//! **From apps**, as with mail: an app edits a Contact and sets `pending: true`;
//! maild writes it to Google and the document becomes Google's copy. A Contact
//! made without a `resourceName` is created at Google; one marked `deleted` is
//! deleted there and then here. An edit made at Google meanwhile (its etag is
//! old) is read again and the app's version written over it: the app's change is
//! the user's latest (a field changed only at Google is lost then; maild keeps
//! no older copy to tell which side changed what). A change Google refuses gets `syncError` and stops being
//! pending; editing it again tries again. With no network it waits.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use fetch::helper::Fetch;
use protocol::db::{Doc, Query};
use serde_json::{Map, Value, json};

use crate::docs::{Docs, replacing};
use crate::gmail;
use crate::people::{self, People};
use crate::sync::{Error, Result, note, now_ms};

/// The documents' type.
pub const CONTACT: &str = "Contact";
/// Fields only apps and maild's bookkeeping set, never Google: a sync from
/// Google leaves them alone on a document that has them (but `pending` ones are
/// not overwritten at all).
const OURS: &[&str] = &["pending", "deleted", "syncError"];

/// The largest photo kept, in bytes. Google's addresses are of ones 100 pixels
/// across, a few KB each.
const MAX_PHOTO: usize = 128 * 1024;
/// After this many photos in a row that can't be fetched now, the rest wait.
const MAX_LATER: usize = 3;

pub struct Contacts<D> {
    docs: D,
    people: Arc<dyn People>,
    clock: Box<dyn Fn() -> i64>,
    /// Addresses with no photo to be had, not asked for again.
    gone: RefCell<HashSet<String>>,
}

fn text<'a>(d: &'a Doc, key: &str) -> Option<&'a str> {
    d.data.get(key).and_then(Value::as_str)
}

fn is_true(d: &Doc, key: &str) -> bool {
    d.data.get(key).and_then(Value::as_bool) == Some(true)
}

/// `data`, Google's copy of the contact in `old`, with the photo already
/// fetched for it, if that's still its photo.
fn with_photo(old: &Map<String, Value>, mut data: Map<String, Value>) -> Map<String, Value> {
    if let Some(photo) = old.get("photo")
        && old.get("photoUrl") == data.get("photoUrl")
    {
        data.insert("photo".into(), photo.clone());
    }
    data
}

/// What to tell the user about a contacts error.
fn plain(e: &Error) -> String {
    let said = e.to_string();
    if said.contains("insufficient authentication scopes") {
        "maild may not read contacts yet: sign in again (osctl mail login) and allow contacts".into()
    } else if said.contains("People API has not been used") || said.contains("SERVICE_DISABLED") {
        "the People API is off for this Google Cloud project: enable it, then sync again".into()
    } else {
        said
    }
}

impl<D: Docs> Contacts<D> {
    pub fn new(docs: D, people: Arc<dyn People>) -> Contacts<D> {
        Contacts { docs, people, clock: Box::new(now_ms), gone: RefCell::default() }
    }

    pub fn with_clock(mut self, clock: impl Fn() -> i64 + 'static) -> Contacts<D> {
        self.clock = Box::new(clock);
        self
    }

    async fn call<T: Send + 'static>(
        &self,
        f: impl FnOnce(&dyn People) -> gmail::Result<T> + Send + 'static,
    ) -> Result<T> {
        let p = self.people.clone();
        tokio::task::spawn_blocking(move || f(&*p))
            .await
            .map_err(|e| Error::Gmail(gmail::Error::Unreachable(e.to_string())))?
            .map_err(Error::Gmail)
    }

    /// Every Contact document, by page.
    async fn all(&self) -> Result<Vec<Doc>> {
        let mut out = Vec::new();
        loop {
            let q = Query { limit: Some(1000), offset: Some(out.len() as u32), ..Query::all(CONTACT) };
            let page = self.docs.query(q).await?;
            let done = page.len() < 1000;
            out.extend(page);
            if done {
                return Ok(out);
            }
        }
    }

    /// The sync token kept in the account's document, if it has synced contacts
    /// with the fields maild reads now (a token is only good for the same ones).
    async fn sync_token(&self) -> Result<Option<String>> {
        let q = Query { limit: Some(1), ..Query::all(crate::sync::ACCOUNT) };
        let account = self.docs.query(q).await?.into_iter().next();
        Ok(account.and_then(|a| {
            let c = a.data.get("contacts")?;
            let same = c.get("fields").and_then(Value::as_str) == Some(people::PERSON_FIELDS);
            c.get("syncToken").filter(|_| same).and_then(Value::as_str).map(str::to_owned)
        }))
    }

    /// Bring the documents up to date with Google; how many contacts there are.
    /// The outcome goes in `MailAccount.contacts`.
    pub async fn sync(&self) -> Result<usize> {
        let result = self.sync_inner().await;
        let fields = match &result {
            Ok((token, count)) => {
                json!({"contacts": {
                    "syncToken": token, "fields": people::PERSON_FIELDS, "count": count,
                    "synced": (self.clock)(), "error": null,
                }})
            }
            Err(e) => json!({"contacts": {"error": plain(e)}}),
        };
        note(&self.docs, fields).await?;
        result.map(|(_, count)| count)
    }

    async fn sync_inner(&self) -> Result<(String, usize)> {
        let token = match self.sync_token().await? {
            Some(t) => match self.read(Some(&t)).await {
                Err(Error::Gmail(gmail::Error::HistoryExpired)) => self.read(None).await?,
                other => other?,
            },
            None => self.read(None).await?,
        };
        let count = self.all().await?.iter().filter(|d| !is_true(d, "deleted")).count();
        Ok((token, count))
    }

    /// Read every page of contacts (since `sync`, or all) into the documents;
    /// the next sync token.
    async fn read(&self, sync: Option<&str>) -> Result<String> {
        let mut docs: HashMap<String, Doc> = HashMap::new();
        for d in self.all().await? {
            if let Some(r) = text(&d, "resourceName") {
                docs.insert(r.to_owned(), d);
            }
        }
        let mut seen = HashSet::new();
        let mut page: Option<String> = None;
        let token = loop {
            let (p, s) = (page.clone(), sync.map(str::to_owned));
            let got = self.call(move |g| g.connections(p.as_deref(), s.as_deref())).await?;
            for person in &got.people {
                let Some(resource) = people::resource_of(person) else { continue };
                seen.insert(resource.to_owned());
                if people::is_deleted(person) {
                    if let Some(d) = docs.remove(resource) {
                        self.docs.delete(&d.id).await?;
                    }
                } else if let Some(data) = people::contact_from(person) {
                    self.save(docs.get(resource), data).await?;
                }
            }
            match got.next_page {
                Some(next) => page = Some(next),
                None => break got.sync_token.unwrap_or_default(),
            }
        };
        // Read in full, a contact not seen is gone from Google (but not one an
        // app is still changing).
        if sync.is_none() {
            for (resource, d) in &docs {
                if !seen.contains(resource) && !is_true(d, "pending") {
                    self.docs.delete(&d.id).await?;
                }
            }
        }
        Ok(token)
    }

    /// Make `doc` (or a new document) hold Google's `data`, unless an app is changing it.
    async fn save(&self, doc: Option<&Doc>, data: Map<String, Value>) -> Result<()> {
        match doc {
            Some(d) if is_true(d, "pending") => Ok(()),
            Some(d) => {
                let mut old = d.data.clone();
                old.retain(|k, _| !OURS.contains(&k.as_str()));
                let patch = replacing(&old, &with_photo(&old, data));
                if !patch.is_empty() {
                    self.docs.update(&d.id, patch).await?;
                }
                Ok(())
            }
            None => self.docs.create(CONTACT, data).await.map(|_| ()).map_err(Error::Docs),
        }
    }

    /// The contacts whose photo is still to be fetched: all, or only `id` if it's one.
    async fn without_photo(&self, id: Option<&str>) -> Result<Vec<Doc>> {
        let mut filter = Map::from_iter([
            ("photoUrl".to_owned(), json!({"$exists": true})),
            ("photo".to_owned(), json!({"$exists": false})),
        ]);
        if let Some(id) = id {
            filter.insert("$id".into(), id.into());
        }
        let q = Query { filter, fields: vec!["photoUrl".into()], limit: Some(10_000), ..Query::all(CONTACT) };
        Ok(self.docs.query(q).await?)
    }

    /// Fetch the photos not fetched yet with `fetch`. One that can't be had now
    /// is asked for again next time.
    pub async fn fetch_photos(&self, fetch: Arc<dyn Fetch + Send + Sync>) -> Result<()> {
        let mut later = 0;
        for d in self.without_photo(None).await? {
            let Some(url) = text(&d, "photoUrl").map(str::to_owned) else { continue };
            if self.gone.borrow().contains(&url) {
                continue;
            }
            let (f, u) = (fetch.clone(), url.clone());
            let got = tokio::task::spawn_blocking(move || webimage::fetch_up_to(f.as_ref(), &u, MAX_PHOTO))
                .await
                .unwrap_or_else(|e| webimage::Outcome::Later(e.to_string()));
            let why = match got {
                webimage::Outcome::Got(bytes) => {
                    later = 0;
                    let hash = self.docs.put_blob(bytes).await?;
                    // Google may have said meanwhile that it's another.
                    let now = self.without_photo(Some(&d.id)).await?;
                    if now.first().and_then(|n| text(n, "photoUrl")) == Some(url.as_str()) {
                        let patch = Map::from_iter([("photo".to_owned(), json!({ "$blob": hash }))]);
                        self.docs.update(&d.id, patch).await?;
                    }
                    continue;
                }
                webimage::Outcome::Later(why) => {
                    log::info!("maild: couldn't fetch a contact's photo now: {why}");
                    later += 1;
                    if later == MAX_LATER {
                        break;
                    }
                    continue;
                }
                webimage::Outcome::Gone(why) => why,
                webimage::Outcome::TooBig(_) => "it's too big".into(),
            };
            log::info!("maild: a contact's photo can't be had: {why}");
            self.gone.borrow_mut().insert(url);
        }
        Ok(())
    }

    /// Write what apps changed to Google. Unreachable Google stops it (the rest
    /// waits); a refusal is noted on that contact and the rest go on.
    pub async fn push(&self) -> Result<()> {
        let q = Query {
            filter: json!({"pending": true}).as_object().cloned().unwrap_or_default(),
            limit: Some(500),
            ..Query::all(CONTACT)
        };
        for d in self.docs.query(q).await? {
            match self.push_one(&d).await {
                Ok(()) => {}
                Err(Error::Gmail(gmail::Error::Unreachable(why))) => {
                    return Err(Error::Gmail(gmail::Error::Unreachable(why)));
                }
                Err(e) => {
                    let patch = json!({"pending": null, "syncError": plain(&e)});
                    self.docs.update(&d.id, patch.as_object().cloned().unwrap_or_default()).await?;
                }
            }
        }
        Ok(())
    }

    async fn push_one(&self, d: &Doc) -> Result<()> {
        let resource = text(d, "resourceName").map(str::to_owned);
        if let Some(r) = &resource
            && !people::valid_resource(r)
        {
            return Err(Error::Docs(format!("{r:?} isn't a contact at Google")));
        }
        if is_true(d, "deleted") {
            if let Some(r) = resource {
                match self.call(move |g| g.delete(&r)).await {
                    Ok(()) | Err(Error::Gmail(gmail::Error::NotFound)) => {}
                    Err(e) => return Err(e),
                }
            }
            return self.docs.delete(&d.id).await.map_err(Error::Docs);
        }
        let person = people::person_from(&d.data);
        let saved = match resource {
            None => self.call(move |g| g.create(&person)).await?,
            Some(r) => match self.update(&r, person.clone()).await {
                // Deleted at Google meanwhile: the user's edit makes it again.
                Err(Error::Gmail(gmail::Error::NotFound)) => {
                    let mut fresh = person;
                    if let Some(o) = fresh.as_object_mut() {
                        o.remove("etag");
                    }
                    self.call(move |g| g.create(&fresh)).await?
                }
                other => other?,
            },
        };
        let data = people::contact_from(&saved)
            .ok_or_else(|| Error::Gmail(gmail::Error::Rejected("Google's answer had no contact".into())))?;
        // The document becomes Google's copy; `pending` and any old error go.
        let patch = replacing(&d.data, &with_photo(&d.data, data));
        if !patch.is_empty() {
            self.docs.update(&d.id, patch).await?;
        }
        Ok(())
    }

    /// Update contact `r` with `person`; if it changed at Google since, read it
    /// again and make the change on top, once.
    async fn update(&self, r: &str, person: Value) -> Result<Value> {
        let (r1, p1) = (r.to_owned(), person.clone());
        match self.call(move |g| g.update(&r1, &p1)).await {
            Err(Error::Gmail(gmail::Error::Conflict)) => {
                let r2 = r.to_owned();
                let now = self.call(move |g| g.person(&r2)).await?;
                let mut again = person;
                again["etag"] = now.get("etag").cloned().unwrap_or(Value::Null);
                let r3 = r.to_owned();
                self.call(move |g| g.update(&r3, &again)).await
            }
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docs::StoreDocs;
    use crate::fake::Fake;

    fn contacts(fake: &Arc<Fake>) -> Contacts<StoreDocs> {
        Contacts::new(StoreDocs::new(), fake.clone()).with_clock(|| 7)
    }

    async fn docs(c: &Contacts<StoreDocs>) -> Vec<Doc> {
        let mut all = c.all().await.unwrap();
        all.sort_by_key(|d| text(d, "name").unwrap_or("").to_owned());
        all
    }

    async fn named(c: &Contacts<StoreDocs>, name: &str) -> Doc {
        docs(c).await.into_iter().find(|d| text(d, "name") == Some(name)).expect(name)
    }

    async fn account(c: &Contacts<StoreDocs>) -> Value {
        let q = Query { limit: Some(1), ..Query::all(crate::sync::ACCOUNT) };
        Value::Object(c.docs.query(q).await.unwrap().remove(0).data)
    }

    async fn edit(c: &Contacts<StoreDocs>, d: &Doc, patch: Value) {
        c.docs.update(&d.id, patch.as_object().cloned().unwrap()).await.unwrap();
    }

    async fn with_account(c: &Contacts<StoreDocs>) {
        let a = json!({"address": "you@example.com"});
        c.docs.create(crate::sync::ACCOUNT, a.as_object().cloned().unwrap()).await.unwrap();
    }

    #[tokio::test]
    async fn a_sync_with_nothing_new_keeps_the_synced_time() {
        use std::sync::atomic::{AtomicI64, Ordering::Relaxed};
        let fake = Arc::new(Fake::sample());
        let now = Arc::new(AtomicI64::new(1_000_000));
        let clock = now.clone();
        let c = Contacts::new(StoreDocs::new(), fake.clone()).with_clock(move || clock.load(Relaxed));
        with_account(&c).await;
        c.sync().await.unwrap();
        assert_eq!(account(&c).await["contacts"]["synced"], 1_000_000);
        let updated = || async {
            let q = Query { limit: Some(1), ..Query::all(crate::sync::ACCOUNT) };
            c.docs.query(q).await.unwrap().remove(0).updated
        };
        let before = updated().await;

        now.store(1_060_000, Relaxed);
        c.sync().await.unwrap();
        assert_eq!(account(&c).await["contacts"]["synced"], 1_000_000);
        assert_eq!(updated().await, before, "the account's document wasn't written");

        now.store(1_000_000 + crate::sync::SYNCED_EVERY_MS, Relaxed);
        c.sync().await.unwrap();
        assert_eq!(account(&c).await["contacts"]["synced"], 1_000_000 + crate::sync::SYNCED_EVERY_MS);
    }

    #[tokio::test]
    async fn contacts_arrive_then_only_changes() {
        let fake = Arc::new(Fake::sample());
        fake.set_contacts_page(2);
        let c = contacts(&fake);
        with_account(&c).await;
        assert_eq!(c.sync().await.unwrap(), 3);
        let names: Vec<_> = docs(&c).await.iter().map(|d| text(d, "name").unwrap().to_owned()).collect();
        assert_eq!(names, ["Priya Natarajan", "Rosa Mendes", "Sam Okafor"]);
        let a = account(&c).await;
        assert_eq!(a["contacts"]["count"], 3);
        assert_eq!(a["contacts"]["synced"], 7);
        let token = a["contacts"]["syncToken"].as_str().unwrap().to_owned();

        // Changed, added and deleted elsewhere.
        fake.edit_contact("people/c2", |p| {
            p["organizations"] = json!([{"name": "Example Builders", "title": "Director"}])
        });
        fake.remove_contact("people/c3");
        fake.add_contact(json!({"names": [{"givenName": "Ada"}]}));
        assert_eq!(c.sync().await.unwrap(), 3);
        assert_eq!(named(&c, "Sam Okafor").await.data["title"], "Director");
        assert!(docs(&c).await.iter().all(|d| text(d, "name") != Some("Priya Natarajan")));
        named(&c, "Ada").await;
        assert_ne!(account(&c).await["contacts"]["syncToken"].as_str().unwrap(), token);
    }

    /// Pretend photos: what's asked for, and whether the network is there.
    #[derive(Default)]
    struct Photos {
        asked: std::sync::Mutex<Vec<String>>,
        down: std::sync::atomic::AtomicBool,
    }

    impl Fetch for Photos {
        fn fetch(&self, req: &fetch::Request) -> std::result::Result<fetch::Fetched, fetch::Error> {
            if self.down.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(fetch::Error::Timeout);
            }
            self.asked.lock().unwrap().push(req.url.clone());
            let side = match req.url.as_str() {
                "https://photos.example/rosa" => 10,
                "https://photos.example/rosa-2" => 20,
                _ => return Ok(fetch::Fetched::Ok(fetch::Response { status: 404, ..Default::default() })),
            };
            Ok(fetch::Fetched::Ok(fetch::Response { status: 200, body: png(side), ..Default::default() }))
        }
    }

    fn png(side: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, side, side);
        enc.set_color(png::ColorType::Grayscale);
        enc.write_header().unwrap().write_image_data(&vec![90u8; (side * side) as usize]).unwrap();
        out
    }

    #[tokio::test]
    async fn photos_are_fetched_once_and_again_when_they_change() {
        use std::sync::atomic::Ordering::Relaxed;
        let fake = Arc::new(Fake::new("you@example.com"));
        let photo = |url: &str| json!([{"url": url}]);
        let rosa = fake.add_contact(
            json!({"names": [{"givenName": "Rosa"}], "photos": photo("https://photos.example/rosa")}),
        );
        fake.add_contact(
            json!({"names": [{"givenName": "Gone"}], "photos": photo("https://photos.example/x")}),
        );
        fake.add_contact(json!({"names": [{"givenName": "Letter"}],
            "photos": [{"url": "https://photos.example/letter", "default": true}]}));
        let c = contacts(&fake);
        with_account(&c).await;
        let web = Arc::new(Photos::default());
        let blob = |side| json!({"$blob": ::db::sha256::hex(&png(side))});
        c.sync().await.unwrap();

        // With no network they wait.
        web.down.store(true, Relaxed);
        c.fetch_photos(web.clone()).await.unwrap();
        assert!(!named(&c, "Rosa").await.data.contains_key("photo"));
        web.down.store(false, Relaxed);
        for _ in 0..2 {
            c.fetch_photos(web.clone()).await.unwrap();
        }
        assert_eq!(named(&c, "Rosa").await.data["photo"], blob(10));
        assert!(!named(&c, "Gone").await.data.contains_key("photo"));
        let mut asked = std::mem::take(&mut *web.asked.lock().unwrap());
        asked.sort();
        assert_eq!(
            asked,
            ["https://photos.example/rosa", "https://photos.example/x"],
            "each once, no letters"
        );

        // Edits, at Google or here, keep it.
        fake.edit_contact(&rosa, |p| p["organizations"] = json!([{"name": "Tram 28"}]));
        c.sync().await.unwrap();
        let d = named(&c, "Rosa").await;
        assert_eq!((&d.data["organization"], &d.data["photo"]), (&json!("Tram 28"), &blob(10)));
        edit(&c, &d, json!({"title": "Driver", "pending": true})).await;
        c.push().await.unwrap();
        let d = named(&c, "Rosa").await;
        assert_eq!((&d.data["title"], &d.data["photo"]), (&json!("Driver"), &blob(10)));
        assert!(!d.data.contains_key("pending"));
        c.fetch_photos(web.clone()).await.unwrap();
        assert!(web.asked.lock().unwrap().is_empty());

        // Another photo, then none.
        fake.edit_contact(&rosa, |p| p["photos"] = photo("https://photos.example/rosa-2"));
        c.sync().await.unwrap();
        c.fetch_photos(web.clone()).await.unwrap();
        assert_eq!(named(&c, "Rosa").await.data["photo"], blob(20));
        fake.edit_contact(&rosa, |p| p["photos"] = json!([]));
        c.sync().await.unwrap();
        assert!(!named(&c, "Rosa").await.data.contains_key("photo"));
    }

    #[tokio::test]
    async fn contacts_read_with_other_fields_are_all_read_again() {
        let fake = Arc::new(Fake::sample());
        let c = contacts(&fake);
        with_account(&c).await;
        c.sync().await.unwrap();
        let q = Query { limit: Some(1), ..Query::all(crate::sync::ACCOUNT) };
        let account = c.docs.query(q).await.unwrap().remove(0);
        // As a maild that read no photos left it.
        edit(&c, &account, json!({"contacts": {"fields": null}})).await;
        assert_eq!(c.sync_token().await.unwrap(), None);
        let sam = named(&c, "Sam Okafor").await;
        edit(&c, &sam, json!({"title": "Stale"})).await;
        c.sync().await.unwrap();
        assert_ne!(named(&c, "Sam Okafor").await.data.get("title"), Some(&json!("Stale")));
        assert!(c.sync_token().await.unwrap().is_some());
    }

    #[tokio::test]
    async fn an_expired_sync_token_reads_everything_again() {
        let fake = Arc::new(Fake::sample());
        let c = contacts(&fake);
        with_account(&c).await;
        c.sync().await.unwrap();
        fake.remove_contact("people/c1");
        fake.expire_contacts_sync();
        assert_eq!(c.sync().await.unwrap(), 2);
        assert!(docs(&c).await.iter().all(|d| text(d, "resourceName") != Some("people/c1")));
    }

    #[tokio::test]
    async fn app_edits_reach_google_and_the_document_becomes_googles_copy() {
        let fake = Arc::new(Fake::sample());
        let c = contacts(&fake);
        with_account(&c).await;
        c.sync().await.unwrap();
        let rosa = named(&c, "Rosa Mendes").await;
        edit(&c, &rosa, json!({"phones": [{"value": "+351 900 000 000", "label": "work"}], "pending": true}))
            .await;
        c.push().await.unwrap();
        let at_google = fake.contacts().into_iter().find(|p| p["resourceName"] == "people/c1").unwrap();
        assert_eq!(at_google["phoneNumbers"], json!([{"value": "+351 900 000 000", "type": "work"}]));
        assert_eq!(at_google["emailAddresses"][0]["value"], "rosa@example.com", "the rest kept");
        let now = named(&c, "Rosa Mendes").await;
        assert!(now.data.get("pending").is_none());
        assert_eq!(now.data["etag"], at_google["etag"]);

        // A new one, and a deleted one.
        let new = json!({"name": "Lena Berg", "given": "Lena", "family": "Berg", "pending": true});
        let made = c.docs.create(CONTACT, new.as_object().cloned().unwrap()).await.unwrap();
        let sam = named(&c, "Sam Okafor").await;
        edit(&c, &sam, json!({"deleted": true, "pending": true})).await;
        c.push().await.unwrap();
        let lena = docs(&c).await.into_iter().find(|d| d.id == made.id).unwrap();
        assert!(text(&lena, "resourceName").is_some_and(people::valid_resource));
        assert_eq!(text(&lena, "name"), Some("Lena Berg"), "Google's display name");
        assert!(fake.contacts().iter().all(|p| p["resourceName"] != "people/c2"));
        assert!(docs(&c).await.iter().all(|d| d.id != sam.id));
        // A sync after brings nothing back twice.
        assert_eq!(c.sync().await.unwrap(), 3);
    }

    #[tokio::test]
    async fn an_edit_on_both_sides_keeps_the_apps_on_top_of_googles() {
        let fake = Arc::new(Fake::sample());
        let c = contacts(&fake);
        with_account(&c).await;
        c.sync().await.unwrap();
        fake.edit_contact("people/c1", |p| p["biographies"] = json!([{"value": "Changed on the phone."}]));
        let rosa = named(&c, "Rosa Mendes").await;
        edit(&c, &rosa, json!({"title": "Guide", "pending": true})).await;
        c.push().await.unwrap();
        let at_google = fake.contacts().into_iter().find(|p| p["resourceName"] == "people/c1").unwrap();
        assert_eq!(at_google["organizations"], json!([{"title": "Guide"}]));
        assert!(named(&c, "Rosa Mendes").await.data.get("pending").is_none());
    }

    #[tokio::test]
    async fn refusals_are_noted_offline_waits_and_pending_edits_survive_a_sync() {
        let fake = Arc::new(Fake::sample());
        let c = contacts(&fake);
        with_account(&c).await;
        c.sync().await.unwrap();
        let rosa = named(&c, "Rosa Mendes").await;
        edit(&c, &rosa, json!({"title": "Guide", "pending": true})).await;
        // A sync meanwhile leaves the app's edit alone.
        fake.edit_contact("people/c1", |p| p["biographies"] = json!([]));
        c.sync().await.unwrap();
        assert_eq!(named(&c, "Rosa Mendes").await.data["title"], "Guide");

        fake.set_failing(Some(gmail::Error::Unreachable("offline".into())));
        assert!(c.push().await.is_err());
        assert_eq!(named(&c, "Rosa Mendes").await.data["pending"], true, "still waiting");
        fake.set_failing(Some(gmail::Error::Rejected("400: Invalid phone".into())));
        c.push().await.unwrap();
        let now = named(&c, "Rosa Mendes").await;
        assert!(now.data.get("pending").is_none());
        assert!(text(&now, "syncError").unwrap().contains("Invalid phone"));
        fake.set_failing(None);

        // A resource name an app wrote that isn't Google's is refused, not sent.
        edit(&c, &now, json!({"resourceName": "people/me/connections", "pending": true})).await;
        c.push().await.unwrap();
        assert!(text(&named(&c, "Rosa Mendes").await, "syncError").unwrap().contains("isn't a contact"));
    }

    #[tokio::test]
    async fn a_missing_scope_says_to_sign_in_again() {
        let fake = Arc::new(Fake::sample());
        let c = contacts(&fake);
        with_account(&c).await;
        fake.set_failing(Some(gmail::Error::Rejected(
            "403: Request had insufficient authentication scopes.".into(),
        )));
        assert!(c.sync().await.is_err());
        assert!(account(&c).await["contacts"]["error"].as_str().unwrap().contains("sign in again"));
    }
}
