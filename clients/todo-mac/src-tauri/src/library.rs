//! The library: the device's photos, PDFs, music, videos and what gathers them, to
//! look at, search and query. None of it is changed here.
//!
//! The documents sync like any others. Their files stay on the backup server until
//! they're asked for ([`crate::cache`]). A query runs on a connection of its own that
//! can only read, so a slow one holds up neither sync nor typing.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use db::Store;
use protocol::db::{Direction, Doc, FindParams, MAX_FIND_LIMIT, OrderBy, Query, SqlResult};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cache::{NoFile, Want};
use crate::core::{Core, NOTE, TODO_TYPES, TYPES, is_server_file};
use crate::feeds::{FEED, FEED_ITEM};
use crate::media::{HEAD, Is, Media, file_name, sniff};

/// Documents in a page.
pub const PAGE: usize = 120;
/// Most rows a query gives.
const MOST_ROWS: usize = 500;
/// Biggest picture to show, in bytes: it's read into memory.
const MOST_PICTURE: u64 = 200 << 20;

/// What the window lists together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Everything,
    Photos,
    Documents,
    Music,
    Videos,
    Albums,
    Playlists,
}

impl Kind {
    fn types(self) -> &'static [&'static str] {
        match self {
            Kind::Everything => &["Document", "Image", "Album", "Video", "Sound", "Track", "Playlist"],
            Kind::Photos => &["Image"],
            Kind::Documents => &["Document"],
            Kind::Music => &["Track"],
            Kind::Videos => &["Video"],
            Kind::Albums => &["Album"],
            Kind::Playlists => &["Playlist"],
        }
    }

    fn order(self) -> Vec<OrderBy> {
        let by = |fields: &[&str], way| fields.iter().map(|f| OrderBy(f.to_string(), way)).collect();
        match self {
            Kind::Everything | Kind::Documents | Kind::Videos => by(&["$created"], Direction::Desc),
            Kind::Photos => by(&["taken"], Direction::Desc),
            Kind::Music => by(&["artist", "album", "discNumber", "trackNumber", "title"], Direction::Asc),
            Kind::Albums | Kind::Playlists => by(&["name"], Direction::Asc),
        }
    }
}

/// The fields the window shows. A PDF's outline, say, stays here.
const FIELDS: [&str; 39] = [
    "title",
    "name",
    "caption",
    "type",
    "tags",
    "blob",
    "thumb",
    "display",
    "turn",
    "width",
    "height",
    "taken",
    "camera",
    "location",
    "author",
    "subject",
    "summary",
    "created",
    "pages",
    "locked",
    "thumbnail",
    "artist",
    "album",
    "albumArtist",
    "trackNumber",
    "discNumber",
    "year",
    "genre",
    "duration",
    "audio",
    "artwork",
    "video",
    "poster",
    "photos",
    "cover",
    "tracks",
    "smart",
    "sound",
    "melody",
];

fn fields() -> Vec<String> {
    FIELDS.iter().map(ToString::to_string).collect()
}

/// How far a list has been read: documents of each type, or of an album or playlist
/// under its id.
pub type Next = BTreeMap<String, u32>;

#[derive(Debug, Clone, Serialize)]
pub struct Page {
    pub docs: Vec<Doc>,
    /// What to ask for the page after with, if there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<Next>,
}

/// A view a query can use.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ViewInfo {
    pub name: String,
    pub columns: Vec<String>,
}

/// The views of documents this app syncs.
fn allowed() -> Vec<&'static str> {
    db::sql::VIEWS.iter().filter(|v| TYPES.contains(&v.1)).map(|v| v.0).collect()
}

/// The ids `doc`'s `field` links to, in order.
fn links(doc: &Doc, field: &str) -> Vec<String> {
    let all = doc.data.get(field).and_then(Value::as_array).into_iter().flatten();
    all.filter_map(|l| Some(l.get("$link")?.as_str()?.to_owned())).collect()
}

fn blob<'a>(doc: &'a Doc, field: &str) -> Option<&'a str> {
    doc.data.get(field)?.get("$blob")?.as_str()
}

/// What SQLite or the views said of `sql`, as a sentence.
fn plainly(said: &str, sql: &str) -> String {
    // rusqlite adds the whole query, and where in it.
    let said = said.split(&format!(" in {sql} at offset")).next().unwrap_or(said).trim();
    let after = |start: &str| said.strip_prefix(start).map(str::trim);
    if let Some(name) = after("no such column:") {
        return format!("There's no column called {name}. Text to match goes in single quotes, like 'jazz'.");
    }
    if let Some(name) = after("no such function:") {
        return format!("There's no function called {name}.");
    }
    if let Some(name) = after("ambiguous column name:") {
        return format!("More than one view has a column called {name}: say which, like tracks.{name}.");
    }
    if let Some(near) = after("near \"").and_then(|s| s.strip_suffix("\": syntax error")) {
        return format!("The query goes wrong at “{near}”.");
    }
    if said == "incomplete input" {
        return "The query stops before it's finished.".into();
    }
    if let Some(name) = after("no such table:")
        .or(after("it may not read"))
        .or(after("there's no table ").and_then(|s| s.split(':').next()))
    {
        return format!("There's no view called {name}. The ones there are, are listed beside the query.");
    }
    if said == "it may only read" || said.ends_with("because it is a view") {
        return "A query can only read: start it with SELECT.".into();
    }
    if said == "SQL is empty or comment only" {
        return "There's no query there.".into();
    }
    if said == "it must be one statement" {
        return "One query at a time: there's something after the semicolon.".into();
    }
    if said.starts_with("it took longer") {
        return format!("The query was stopped: {said}.");
    }
    let mut chars = said.chars();
    let first = chars.next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    format!("{first}{}.", chars.as_str().trim_end_matches('.'))
}

impl Core {
    /// Documents of `kind`, a page of [`PAGE`] from `next` on (the start, if empty).
    /// `within` is an album or playlist, for only what's in it, in its order.
    pub fn library(&self, kind: Kind, within: Option<&str>, next: &Next) -> Result<Page, String> {
        let store = self.store.lock().expect("store lock");
        match within {
            Some(id) => within_page(&store, id, next),
            None => page(&store, kind, next),
        }
        .map_err(|e| e.to_string())
    }

    /// Documents of `kind` with words starting with those of `text`, the best first:
    /// the first [`MAX_FIND_LIMIT`].
    pub fn search_library(&self, kind: Kind, text: &str) -> Result<Vec<Doc>, String> {
        let params = FindParams {
            text: text.into(),
            types: kind.types().iter().map(ToString::to_string).collect(),
            limit: Some(MAX_FIND_LIMIT),
            fields: Vec::new(),
            ..Default::default()
        };
        let store = self.store.lock().expect("store lock");
        let hits = store.find(&params).map_err(|e| e.to_string())?;
        hits.iter().map(|h| store.get(&h.id).map(shown).map_err(|e| e.to_string())).collect()
    }

    /// Document `id`, if it's one the window can show.
    pub fn library_doc(&self, id: &str) -> Result<Option<Doc>, String> {
        let store = self.store.lock().expect("store lock");
        match store.get(id) {
            Ok(d) if TODO_TYPES.contains(&&*d.doc_type) => Ok(Some(d)),
            Ok(d) if d.doc_type == NOTE => Ok((!is_server_file(&d)).then_some(d)),
            // The feeds have a place of their own.
            Ok(d) if [FEED, FEED_ITEM].contains(&&*d.doc_type) => Ok(None),
            Ok(d) if TYPES.contains(&&*d.doc_type) => Ok(Some(shown(d))),
            Ok(_) | Err(db::Error::NotFound(_)) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    /// The views a query can use, and their columns.
    pub fn views(&self) -> Result<Vec<ViewInfo>, String> {
        let mut store = Store::open_reader(&self.database()).map_err(|e| e.to_string())?;
        let allowed = allowed();
        allowed
            .iter()
            .map(|name| {
                let found = store.sql(&format!("SELECT * FROM {name}"), &allowed, 0);
                let columns = found.map_err(|e| e.to_string())?.columns;
                Ok(ViewInfo { name: name.to_string(), columns })
            })
            .collect()
    }

    /// The answer to `sql`: one query, over [`Core::views`] and nothing else.
    pub fn query(&self, sql: &str) -> Result<SqlResult, String> {
        let mut store = Store::open_reader(&self.database()).map_err(|e| e.to_string())?;
        store.sql(sql, &allowed(), MOST_ROWS).map_err(|e| match e {
            db::Error::Invalid(why) => plainly(&why, sql),
            e => plainly(&e.to_string(), sql),
        })
    }

    /// Call `f` with where blob `hash` is, downloading it first if need be.
    fn with_file<T>(
        &self,
        hash: &str,
        want: Want,
        progress: &mut dyn FnMut(u64, u64),
        f: impl FnOnce(&Path, Media) -> Result<T, NoFile>,
    ) -> Result<T, NoFile> {
        let (vault, client) = {
            let keys = self.keys.lock().expect("keys lock");
            let k = keys.as_ref().ok_or(NoFile::NotJoined)?;
            (k.vault.clone(), k.client(0))
        };
        self.files.with((&vault, &client, &self.file_record()), hash, want, progress, |path| {
            let mut head = Vec::new();
            std::fs::File::open(path)
                .and_then(|f| f.take(HEAD as u64).read_to_end(&mut head))
                .map_err(|e| NoFile::Other(format!("Couldn't read the file: {e}")))?;
            let media = sniff(&head).ok_or_else(|| {
                NoFile::Other("This isn't a kind of file the app opens: it may not be what it says.".into())
            })?;
            f(path, media)
        })
    }

    /// The picture that's blob `hash`: its MIME type and its bytes.
    pub fn picture(&self, hash: &str, want: Want) -> Result<(&'static str, Vec<u8>), NoFile> {
        self.with_file(hash, want, &mut |_, _| {}, |path, media| {
            let size = path.metadata().map_or(0, |m| m.len());
            if media.is != Is::Picture || size > MOST_PICTURE {
                return Err(NoFile::Other("This isn't a picture the app can show.".into()));
            }
            let bytes = std::fs::read(path);
            Ok((media.mime, bytes.map_err(|e| NoFile::Other(format!("Couldn't read the picture: {e}")))?))
        })
    }

    /// Download what the window shows of photo `id`, large: its display version if it
    /// has one, else the photo.
    pub fn fetch_picture(&self, id: &str, progress: &mut dyn FnMut(u64, u64)) -> Result<(), String> {
        let doc = self.store.lock().expect("store lock").get(id).map_err(|e| e.to_string())?;
        let hash = blob(&doc, "display").or(blob(&doc, "blob"));
        let hash = hash.filter(|_| doc.doc_type == "Image").ok_or("This isn't a photo.")?;
        self.with_file(hash, Want::Picked, progress, |_, _| Ok(())).map_err(|e| e.to_string())
    }

    /// Document `id`'s file, with a name and extension of its own, to open in another app.
    pub fn file_to_open(&self, id: &str, progress: &mut dyn FnMut(u64, u64)) -> Result<PathBuf, String> {
        let doc = self.store.lock().expect("store lock").get(id).map_err(|e| e.to_string())?;
        let (field, is) = match &*doc.doc_type {
            "Document" => ("blob", Is::Pdf),
            "Image" => ("blob", Is::Picture),
            "Track" => ("audio", Is::Sound),
            "Video" => ("video", Is::Video),
            _ => return Err("This has no file to open.".into()),
        };
        let hash = blob(&doc, field).ok_or("This has no file to open.")?;
        self.with_file(hash, Want::Picked, progress, |path, media| {
            // A song may be in an MP4 that doesn't say it's only sound.
            let song = is == Is::Sound && media.mime == "video/mp4";
            if media.is != is && !song {
                return Err(NoFile::Other("This file isn't what it says it is, so it wasn't opened.".into()));
            }
            let ext = if song { "m4a" } else { media.ext };
            self.files.named(hash, path, &file_name(&title(&doc), ext))
        })
        .map_err(|e| e.to_string())
    }
}

/// What to call `doc`'s file.
fn title(doc: &Doc) -> String {
    let text = |field: &str| doc.data.get(field).and_then(Value::as_str).filter(|s| !s.trim().is_empty());
    let name = text("title").or(text("caption")).or(text("name"));
    name.unwrap_or(if doc.doc_type == "Image" { "Photo" } else { "Untitled" }).to_owned()
}

/// `doc` with only [`FIELDS`] of its data.
fn shown(mut doc: Doc) -> Doc {
    doc.data.retain(|k, _| FIELDS.contains(&k.as_str()));
    doc
}

/// The next [`PAGE`] of an album or playlist. What it links to that isn't here is passed over.
fn within_page(store: &Store, id: &str, next: &Next) -> db::Result<Page> {
    let holder = store.get(id)?;
    let all = links(&holder, if holder.doc_type == "Album" { "photos" } else { "tracks" });
    let from = next.get(id).map_or(0, |n| *n as usize).min(all.len());
    let to = (from + PAGE).min(all.len());
    let mut docs = Vec::new();
    for link in &all[from..to] {
        match store.get(link) {
            Ok(d) if matches!(&*d.doc_type, "Image" | "Track") => docs.push(shown(d)),
            Ok(_) | Err(db::Error::NotFound(_)) => {}
            Err(e) => return Err(e),
        }
    }
    let next = (to < all.len()).then(|| Next::from([(id.to_owned(), to as u32)]));
    Ok(Page { docs, next })
}

/// The next [`PAGE`] of `kind`. Each of its types is read in order from where the last
/// page left it, and the first of them all taken.
fn page(store: &Store, kind: Kind, next: &Next) -> db::Result<Page> {
    let mut docs = Vec::new();
    let mut more = false;
    for t in kind.types() {
        let q = Query {
            order_by: kind.order(),
            // One more, to know whether there's a page after.
            limit: Some(PAGE as u32 + 1),
            offset: next.get(*t).copied(),
            fields: fields(),
            ..Query::all(*t)
        };
        docs.extend(store.query(&q)?);
    }
    if kind.types().len() > 1 {
        docs.sort_by(|a, b| (b.created, &b.id).cmp(&(a.created, &a.id)));
    }
    if docs.len() > PAGE {
        more = true;
        docs.truncate(PAGE);
    }
    let mut read = next.clone();
    for d in &docs {
        *read.entry(d.doc_type.clone()).or_default() += 1;
    }
    Ok(Page { docs, next: more.then_some(read) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mistakes_in_a_query_are_told_plainly() {
        let sql = "SELECT x FROM tracks";
        let told = plainly("no such column: x in SELECT x FROM tracks at offset 7", sql);
        assert!(told.starts_with("There's no column called x."), "{told}");
        assert_eq!(
            plainly("near \"FORM\": syntax error", "SELECT 1 FORM"),
            "The query goes wrong at “FORM”."
        );
        assert!(
            plainly("there's no table emails: only notes, todos", "")
                .starts_with("There's no view called emails.")
        );
        assert_eq!(plainly("something else", ""), "Something else.");
    }
}
