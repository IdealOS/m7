//! What maild needs from Google Contacts (the People API), as a trait: the real
//! API over HTTPS ([`crate::google`]) or the pretend account ([`crate::fake`]).
//!
//! A contact is kept as a `Contact` document with flat, simple fields an app can
//! edit (see `protocol::mail`), read from and written back to Google's `Person`
//! JSON by [`contact_from`] and [`person_from`]. Only the fields here are
//! written back ([`UPDATE_FIELDS`]); anything else on the contact at Google
//! (groups, relations) is left as it is. A photo the user gave the contact, or
//! the person gave themselves, is read but never written.

use serde_json::{Map, Value, json};

use crate::gmail::{Error, Result};

/// The fields maild reads for each contact.
pub const PERSON_FIELDS: &str =
    "names,emailAddresses,phoneNumbers,addresses,organizations,birthdays,biographies,urls,photos,metadata";
/// The fields maild writes back.
pub const UPDATE_FIELDS: &str =
    "names,emailAddresses,phoneNumbers,addresses,organizations,birthdays,biographies,urls";

/// The most entries of one kind (emails, phones, ...) kept for a contact, and
/// the longest text kept in a field, in characters.
const MAX_ENTRIES: usize = 50;
const MAX_TEXT: usize = 2000;

/// One page of contacts.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PeoplePage {
    /// Google's `Person` JSON, each with its `resourceName` and `etag`; in an
    /// incremental page, deleted ones have `metadata.deleted`.
    pub people: Vec<Value>,
    pub next_page: Option<String>,
    /// On the last page: where the next incremental sync starts from.
    pub sync_token: Option<String>,
}

/// Google Contacts, as maild uses it. Methods block, like [`crate::gmail::Gmail`]'s.
pub trait People: Send + Sync {
    /// A page of the account's contacts: all of them, or with `sync` those
    /// changed since that sync token ([`Error::HistoryExpired`] if it's too old).
    fn connections(&self, page: Option<&str>, sync: Option<&str>) -> Result<PeoplePage>;
    /// One contact as it is now.
    fn person(&self, resource: &str) -> Result<Value>;
    /// Make a contact; Google's copy of it.
    fn create(&self, person: &Value) -> Result<Value>;
    /// Change the [`UPDATE_FIELDS`] of a contact (`person` carries the `etag` it
    /// was read with: [`Error::Conflict`] if it has changed since).
    fn update(&self, resource: &str, person: &Value) -> Result<Value>;
    fn delete(&self, resource: &str) -> Result<()>;
}

/// `people.connections.list`'s answer.
pub fn page_from(v: &Value) -> Result<PeoplePage> {
    if !v.is_object() {
        return Err(Error::Rejected("Google sent a page of contacts maild couldn't read".into()));
    }
    let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    let people = v.get("connections").and_then(Value::as_array).cloned().unwrap_or_default();
    Ok(PeoplePage { people, next_page: text("nextPageToken"), sync_token: text("nextSyncToken") })
}

/// Whether an incremental page says this contact was deleted.
pub fn is_deleted(person: &Value) -> bool {
    person.pointer("/metadata/deleted").and_then(Value::as_bool) == Some(true)
}

/// A contact's resource name, if it's one Google would give (`people/c123`).
pub fn resource_of(person: &Value) -> Option<&str> {
    person.get("resourceName").and_then(Value::as_str).filter(|r| valid_resource(r))
}

/// Whether `r` is shaped like a contact's resource name: `people/` and then
/// letters, digits, `_` or `-`. It goes into a URL path, and apps can write a
/// Contact document's fields, so nothing else may pass.
pub fn valid_resource(r: &str) -> bool {
    r.strip_prefix("people/").is_some_and(|id| {
        !id.is_empty()
            && id.len() <= 100
            && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    })
}

fn cut(s: &str) -> String {
    s.chars().filter(|c| !c.is_control() || *c == '\n').take(MAX_TEXT).collect()
}

fn str_at<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.trim().is_empty())
}

/// The first entry of `key` (Google marks one `primary`, and lists it first).
fn first<'a>(p: &'a Value, key: &str) -> Option<&'a Value> {
    p.get(key).and_then(Value::as_array).and_then(|a| a.first())
}

/// Entries of `key` as `[{value, label?}]` (the Contact schema's labeled
/// values), from each entry's `from` and `type`.
fn entries(p: &Value, key: &str, from: &str) -> Value {
    let list = p.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let out: Vec<Value> = list
        .iter()
        .filter_map(|e| {
            let value = str_at(e, from)?;
            let mut m = Map::new();
            m.insert("value".into(), cut(value.trim()).into());
            if let Some(t) = str_at(e, "type") {
                m.insert("label".into(), cut(t).into());
            }
            Some(Value::Object(m))
        })
        .take(MAX_ENTRIES)
        .collect();
    Value::Array(out)
}

/// An address's parts: the Contact schema's names and Google's.
const ADDRESS_PARTS: [(&str, &str); 8] = [
    ("street", "streetAddress"),
    ("extended", "extendedAddress"),
    ("poBox", "poBox"),
    ("city", "city"),
    ("region", "region"),
    ("postalCode", "postalCode"),
    ("country", "country"),
    ("countryCode", "countryCode"),
];

/// Addresses as the Contact schema keeps them: `value`, the address as text
/// (Google's `formattedValue`, or failing that its parts, a line each), the
/// `label`, and each part Google has, so they go back as they came.
fn addresses(p: &Value) -> Value {
    let list = p.get("addresses").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let out: Vec<Value> = list
        .iter()
        .filter_map(|e| {
            let mut m = Map::new();
            for (ours, theirs) in ADDRESS_PARTS {
                if let Some(v) = str_at(e, theirs) {
                    m.insert(ours.into(), cut(v.trim()).into());
                }
            }
            let value = match str_at(e, "formattedValue") {
                Some(v) => cut(v.trim()),
                None => ["street", "extended", "poBox", "city", "region", "postalCode", "country"]
                    .iter()
                    .filter_map(|k| m.get(*k).and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("\n"),
            };
            if value.is_empty() {
                return None;
            }
            m.insert("value".into(), value.into());
            if let Some(t) = str_at(e, "type") {
                m.insert("label".into(), cut(t).into());
            }
            Some(Value::Object(m))
        })
        .take(MAX_ENTRIES)
        .collect();
    Value::Array(out)
}

/// A Contact document's data from Google's `Person`: None without a resource name.
pub fn contact_from(p: &Value) -> Option<Map<String, Value>> {
    let resource = resource_of(p)?;
    let mut c = Map::new();
    c.insert("resourceName".into(), resource.into());
    if let Some(e) = str_at(p, "etag") {
        c.insert("etag".into(), e.into());
    }
    if let Some(n) = first(p, "names") {
        let display = str_at(n, "displayName").or_else(|| str_at(n, "unstructuredName"));
        for (key, v) in
            [("name", display), ("given", str_at(n, "givenName")), ("family", str_at(n, "familyName"))]
        {
            if let Some(v) = v {
                c.insert(key.into(), cut(v).into());
            }
        }
    }
    c.insert("emails".into(), entries(p, "emailAddresses", "value"));
    c.insert("phones".into(), entries(p, "phoneNumbers", "value"));
    c.insert("addresses".into(), addresses(p));
    c.insert("urls".into(), entries(p, "urls", "value"));
    if let Some(o) = first(p, "organizations") {
        if let Some(v) = str_at(o, "name") {
            c.insert("organization".into(), cut(v).into());
        }
        if let Some(v) = str_at(o, "title") {
            c.insert("title".into(), cut(v).into());
        }
    }
    if let Some(b) = first(p, "birthdays").and_then(|b| b.get("date")).and_then(birthday) {
        c.insert("birthday".into(), b.into());
    }
    if let Some(v) = first(p, "biographies").and_then(|b| str_at(b, "value")) {
        c.insert("notes".into(), cut(v).into());
    }
    // Not the letter Google draws for someone without one.
    let photos = p.get("photos").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let photo = photos.iter().find(|f| f.get("default").and_then(Value::as_bool) != Some(true));
    if let Some(url) = photo.and_then(|f| str_at(f, "url")) {
        c.insert("photoUrl".into(), url.into());
    }
    let updated = p
        .pointer("/metadata/sources")
        .and_then(Value::as_array)
        .and_then(|s| s.iter().find(|s| s.get("type").and_then(Value::as_str) == Some("CONTACT")))
        .and_then(|s| str_at(s, "updateTime"))
        .and_then(rfc3339_ms);
    if let Some(ms) = updated {
        c.insert("updated".into(), ms.into());
    }
    // The schema needs a name: failing one, what else says who it is.
    if !c.contains_key("name") {
        let shown = ["organization"]
            .iter()
            .find_map(|k| c.get(*k).and_then(Value::as_str).map(str::to_owned))
            .or_else(|| {
                ["emails", "phones"]
                    .iter()
                    .find_map(|k| c.get(*k)?.pointer("/0/value")?.as_str().map(str::to_owned))
            })
            .unwrap_or_else(|| "(no name)".into());
        c.insert("name".into(), shown.into());
    }
    Some(c)
}

/// A birthday as text: `1990-04-12`, or `--04-12` without a year.
fn birthday(d: &Value) -> Option<String> {
    let n = |k: &str| d.get(k).and_then(Value::as_u64).filter(|n| *n > 0);
    let (month, day) = (n("month")?, n("day")?);
    if month > 12 || day > 31 {
        return None;
    }
    Some(match n("year").filter(|y| *y < 10_000) {
        Some(y) => format!("{y:04}-{month:02}-{day:02}"),
        None => format!("--{month:02}-{day:02}"),
    })
}

/// Google's `date` for a birthday written as [`birthday`] writes it.
fn birthday_date(text: &str) -> Option<Value> {
    let (year, rest) = match text.strip_prefix("--") {
        Some(rest) => (None, rest),
        None => {
            let (y, rest) = text.split_once('-')?;
            (Some(y.parse::<u32>().ok()?), rest)
        }
    };
    let (m, d) = rest.split_once('-')?;
    let (month, day) = (m.parse::<u32>().ok()?, d.parse::<u32>().ok()?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some(match year {
        Some(y) => json!({"year": y, "month": month, "day": day}),
        None => json!({"month": month, "day": day}),
    })
}

/// Milliseconds since the Unix epoch from an RFC 3339 time in UTC
/// (`2026-11-30T09:00:00.123Z`).
fn rfc3339_ms(t: &str) -> Option<i64> {
    let b = t.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || !t.ends_with('Z') {
        return None;
    }
    let num = |r: std::ops::Range<usize>| t.get(r)?.parse::<i64>().ok();
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, s) = (num(11..13)?, num(14..16)?, num(17..19)?);
    let frac = t.get(19..t.len() - 1).unwrap_or("");
    let ms = match frac.strip_prefix('.') {
        Some(f) if !f.is_empty() && f.bytes().all(|c| c.is_ascii_digit()) => {
            format!("{f:0<3}")[..3].parse::<i64>().ok()?
        }
        _ => 0,
    };
    // Days from civil (Howard Hinnant's algorithm).
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (mo + if mo > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 24 + h) * 60 + mi) * 60_000 + s * 1000 + ms)
}

/// Google's `Person` for a Contact's data: the [`UPDATE_FIELDS`], and its
/// `etag` if it has one. Empty lists clear what Google has.
pub fn person_from(c: &Map<String, Value>) -> Value {
    let text = |k: &str| c.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let mut p = Map::new();
    if let Some(e) = text("etag") {
        p.insert("etag".into(), e.into());
    }
    let mut name = Map::new();
    if let Some(g) = text("given") {
        name.insert("givenName".into(), g.into());
    }
    if let Some(f) = text("family") {
        name.insert("familyName".into(), f.into());
    }
    if name.is_empty()
        && let Some(n) = text("name")
    {
        name.insert("unstructuredName".into(), n.into());
    }
    p.insert("names".into(), if name.is_empty() { json!([]) } else { json!([name]) });
    let list = |key: &str, to: &str| -> Value {
        let items = c.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        Value::Array(
            items
                .iter()
                .filter_map(|e| {
                    let v =
                        e.get("value").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())?;
                    let mut m = Map::new();
                    m.insert(to.into(), v.into());
                    if let Some(l) = e.get("label").and_then(Value::as_str).filter(|l| !l.trim().is_empty()) {
                        m.insert("type".into(), l.trim().into());
                    }
                    Some(Value::Object(m))
                })
                .take(MAX_ENTRIES)
                .collect(),
        )
    };
    p.insert("emailAddresses".into(), list("emails", "value"));
    p.insert("phoneNumbers".into(), list("phones", "value"));
    // An address goes as its text and its parts: Google keeps both, and builds
    // the text from the parts only when it has none.
    let mut addresses = list("addresses", "formattedValue");
    let given = c.get("addresses").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let with_value =
        given.iter().filter(|e| e.get("value").and_then(Value::as_str).is_some_and(|v| !v.trim().is_empty()));
    if let Some(out) = addresses.as_array_mut() {
        for (a, e) in out.iter_mut().zip(with_value) {
            for (ours, theirs) in ADDRESS_PARTS {
                if let Some(v) = e.get(ours).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
                {
                    a[theirs] = v.into();
                }
            }
        }
    }
    p.insert("addresses".into(), addresses);
    p.insert("urls".into(), list("urls", "value"));
    let mut org = Map::new();
    if let Some(v) = text("organization") {
        org.insert("name".into(), v.into());
    }
    if let Some(v) = text("title") {
        org.insert("title".into(), v.into());
    }
    p.insert("organizations".into(), if org.is_empty() { json!([]) } else { json!([org]) });
    let birthday = text("birthday").and_then(birthday_date);
    p.insert("birthdays".into(), birthday.map_or(json!([]), |d| json!([{"date": d}])));
    let notes = text("notes");
    p.insert(
        "biographies".into(),
        notes.map_or(json!([]), |n| json!([{"value": n, "contentType": "TEXT_PLAIN"}])),
    );
    Value::Object(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rosa() -> Value {
        json!({
            "resourceName": "people/c1",
            "etag": "%EgUBAgMuNxo",
            "metadata": {"sources": [
                {"type": "PROFILE", "id": "1", "updateTime": "2020-01-01T00:00:00Z"},
                {"type": "CONTACT", "id": "c1", "updateTime": "2026-11-30T09:00:00.5Z"}
            ]},
            "names": [{"displayName": "Rosa Mendes", "givenName": "Rosa", "familyName": "Mendes"}],
            "emailAddresses": [
                {"value": "rosa@example.com", "type": "home", "formattedType": "Home"},
                {"value": "  ", "type": "work"},
                {"value": "rosa@work.example", "type": "work"}
            ],
            "phoneNumbers": [{"value": "+351 912 345 678", "canonicalForm": "+351912345678", "type": "mobile"}],
            "addresses": [{
                "formattedValue": "Rua Augusta 1\n1100-048 Lisboa\nPortugal", "type": "home",
                "streetAddress": "Rua Augusta 1", "postalCode": "1100-048", "city": "Lisboa",
                "country": "Portugal", "countryCode": "PT"
            }],
            "organizations": [{"name": "Tram 28 Ltd", "title": "Driver"}],
            "birthdays": [{"date": {"month": 4, "day": 12}}],
            "biographies": [{"value": "Met in Lisbon.", "contentType": "TEXT_PLAIN"}],
            "urls": [{"value": "https://rosa.example"}],
            "photos": [
                {"url": "https://photos.example/letter-r=s100", "default": true},
                {"url": "https://photos.example/rosa=s100"}
            ]
        })
    }

    #[test]
    fn a_person_becomes_a_contact() {
        let c = contact_from(&rosa()).unwrap();
        assert_eq!(
            Value::Object(c),
            json!({
                "resourceName": "people/c1",
                "etag": "%EgUBAgMuNxo",
                "name": "Rosa Mendes", "given": "Rosa", "family": "Mendes",
                "emails": [{"value": "rosa@example.com", "label": "home"}, {"value": "rosa@work.example", "label": "work"}],
                "phones": [{"value": "+351 912 345 678", "label": "mobile"}],
                "addresses": [{
                    "value": "Rua Augusta 1\n1100-048 Lisboa\nPortugal", "label": "home",
                    "street": "Rua Augusta 1", "postalCode": "1100-048", "city": "Lisboa",
                    "country": "Portugal", "countryCode": "PT"
                }],
                "urls": [{"value": "https://rosa.example"}],
                "organization": "Tram 28 Ltd", "title": "Driver",
                "birthday": "--04-12",
                "notes": "Met in Lisbon.",
                "photoUrl": "https://photos.example/rosa=s100",
                "updated": 1_796_029_200_500i64
            })
        );
        assert!(contact_from(&json!({"names": []})).is_none(), "no resource name");
        let unnamed = json!({"resourceName": "people/c5", "emailAddresses": [{"value": "who@example.com"}]});
        assert_eq!(contact_from(&unnamed).unwrap()["name"], "who@example.com", "the schema needs a name");
        assert!(contact_from(&json!({"resourceName": "contactGroups/x"})).is_none());
        for bad in ["people/", "people/me/connections", "people/c1?x=1", "people/../x", "people/c1#", "c1"] {
            assert!(!valid_resource(bad), "{bad}");
        }
        assert!(valid_resource("people/c8571904_Ab-3"));
    }

    #[test]
    fn a_contact_goes_back_as_the_same_person() {
        let c = contact_from(&rosa()).unwrap();
        let p = person_from(&c);
        assert_eq!(p["etag"], "%EgUBAgMuNxo");
        assert_eq!(p["names"], json!([{"givenName": "Rosa", "familyName": "Mendes"}]));
        assert_eq!(p["emailAddresses"][1], json!({"value": "rosa@work.example", "type": "work"}));
        assert_eq!(p["birthdays"], json!([{"date": {"month": 4, "day": 12}}]));
        assert_eq!(p["addresses"], rosa()["addresses"], "an address goes back with its parts");
        // Read back, it's the same contact (but for what only Google fills in).
        let mut back = p.clone();
        back["resourceName"] = "people/c1".into();
        back["names"][0]["displayName"] = "Rosa Mendes".into();
        let mut again = contact_from(&back).unwrap();
        let mut c = c;
        c.remove("updated");
        assert!(p.get("photos").is_none(), "photos aren't written");
        c.remove("photoUrl");
        again.remove("updated");
        assert_eq!(again, c);
    }

    #[test]
    fn cleared_fields_clear_google_and_a_bare_name_is_unstructured() {
        let c = json!({"name": "Plumber", "emails": [], "birthday": "1990-02-30x"});
        let p = person_from(c.as_object().unwrap());
        assert_eq!(p["names"], json!([{"unstructuredName": "Plumber"}]));
        assert_eq!(p["emailAddresses"], json!([]));
        assert_eq!(p["organizations"], json!([]));
        assert_eq!(p["birthdays"], json!([]), "a birthday that isn't one");
        assert!(p.get("etag").is_none(), "a new contact");
    }

    #[test]
    fn addresses_keep_their_parts_or_just_their_text() {
        let parts_only = json!({"resourceName": "people/c3", "addresses": [
            {"streetAddress": "1 Main St", "city": "Springfield", "region": "IL", "type": "work"},
            {"formattedValue": "  "}
        ]});
        let c = contact_from(&parts_only).unwrap();
        assert_eq!(
            c["addresses"],
            json!([{"value": "1 Main St\nSpringfield\nIL", "label": "work", "street": "1 Main St", "city": "Springfield", "region": "IL"}]),
            "no text from Google: the parts, a line each; nothing at all: left out"
        );
        let text_only =
            json!({"addresses": [{"value": ""}, {"value": "Somewhere\nFar", "label": "home", "city": " "}]});
        let p = person_from(text_only.as_object().unwrap());
        assert_eq!(
            p["addresses"],
            json!([{"formattedValue": "Somewhere\nFar", "type": "home"}]),
            "blank parts aren't sent"
        );
    }

    #[test]
    fn birthdays_and_times_read_both_ways() {
        assert_eq!(birthday(&json!({"year": 1990, "month": 4, "day": 2})).as_deref(), Some("1990-04-02"));
        assert_eq!(birthday(&json!({"month": 13, "day": 2})), None);
        assert_eq!(birthday_date("1990-04-02"), Some(json!({"year": 1990, "month": 4, "day": 2})));
        assert_eq!(birthday_date("--12-31"), Some(json!({"month": 12, "day": 31})));
        assert_eq!(birthday_date("12/31"), None);
        assert_eq!(rfc3339_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(rfc3339_ms("2000-03-01T00:00:01.25Z"), Some(951_868_801_250));
        assert_eq!(rfc3339_ms("2000-03-01T00:00:01+01:00"), None);
    }

    #[test]
    fn pages_and_deletions_are_read() {
        let page = page_from(&json!({
            "connections": [rosa(), {"resourceName": "people/c2", "metadata": {"deleted": true}}],
            "nextSyncToken": "s1"
        }))
        .unwrap();
        assert_eq!(page.people.len(), 2);
        assert_eq!((page.next_page, page.sync_token.as_deref()), (None, Some("s1")));
        assert!(is_deleted(&page.people[1]) && !is_deleted(&page.people[0]));
        assert_eq!(page_from(&json!({})).unwrap().people.len(), 0, "no contacts at all");
        assert!(page_from(&json!([])).is_err());
    }

    #[test]
    fn long_and_many_are_cut() {
        let many: Vec<Value> =
            (0..80).map(|i| json!({"value": format!("a{i}@x"), "type": "x".repeat(5000)})).collect();
        let c = contact_from(&json!({"resourceName": "people/c9", "emailAddresses": many})).unwrap();
        let emails = c["emails"].as_array().unwrap();
        assert_eq!(emails.len(), MAX_ENTRIES);
        assert_eq!(emails[0]["label"].as_str().unwrap().len(), MAX_TEXT);
    }
}
