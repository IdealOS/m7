//! The `zim` service (see `protocol::zim`): offline wikis, from the ZIM
//! archives (Kiwix's Wikipedia and others) in a folder.
//!
//! [`zim`] reads archives (from the ZIM Reader app): only the header and
//! MIME list on opening, and the rest with positioned reads as it's needed,
//! decompressing clusters with decoders written in Rust. [`Zimd`] answers the
//! bus, keeping each archive open once it's been used. An article's HTML is
//! made into a tree by the sandboxed [`worker`].

pub mod fake;
pub mod worker;
pub mod zim;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use bus_client::service::{error, parse, to_value};
use bus_client::{Client, Incoming};
use protocol::BusError;
use protocol::bus::code as bus_code;
use protocol::zim::{
    ArchiveInfo, ArchiveParams, ArchivesResult, Article, ArticleParams, MAX_HITS, MAX_TEXT, ZimHit,
    ZimSearchParams, ZimSearchResult, code, method,
};
use serde_json::Value;
use zim::{Archive, Entry};

/// An article read: its entry, path, bytes and MIME type.
type Read = (Entry, String, Vec<u8>, String);

/// How many archives are kept open at once.
const MAX_OPEN: usize = 8;

/// Makes an article's HTML into a tree's JSON: the sandboxed worker, or (in
/// tests and screenshots) [`worker::work`] itself.
pub type Tree = Arc<dyn Fn(&[u8]) -> Result<Value, String> + Send + Sync>;

pub struct Zimd {
    dir: PathBuf,
    tree: Tree,
    /// The archives opened, by id.
    open: RefCell<HashMap<String, Arc<Archive>>>,
}

impl Zimd {
    /// Archives from `dir`, their articles made into trees by `tree`.
    pub fn new(dir: PathBuf, tree: Tree) -> Zimd {
        Zimd { dir, tree, open: Default::default() }
    }

    /// Archive `id`, opened if it isn't yet.
    async fn archive(&self, id: &str) -> Result<Arc<Archive>, BusError> {
        if !valid_id(id) {
            return Err(error(code::NOT_FOUND, format!("no archive {id:?}")));
        }
        if let Some(a) = self.open.borrow().get(id) {
            return Ok(a.clone());
        }
        let path = self.dir.join(id);
        let opened = blocking(move || Archive::open(&path).map_err(|e| e.to_string())).await?;
        let a = match opened {
            Ok(a) => Arc::new(a),
            Err(e) if !self.dir.join(id).is_file() => {
                return Err(error(code::NOT_FOUND, format!("no archive {id:?}: {e}")));
            }
            Err(e) => return Err(error(code::UNREADABLE, format!("can't read {id}: {e}"))),
        };
        let mut open = self.open.borrow_mut();
        if open.len() >= MAX_OPEN {
            open.clear();
        }
        open.insert(id.to_owned(), a.clone());
        Ok(a)
    }

    pub async fn handle(&self, method: &str, params: Value) -> Result<Value, BusError> {
        match method {
            method::ARCHIVES => {
                let dir = self.dir.clone();
                let archives = blocking(move || list(&dir)).await?;
                Ok(to_value(ArchivesResult { archives }))
            }
            method::SEARCH => {
                let p: ZimSearchParams = parse(params)?;
                if p.text.trim().is_empty() || p.text.len() > MAX_TEXT {
                    return Err(error(bus_code::BAD_REQUEST, format!("text is 1 to {MAX_TEXT} bytes")));
                }
                let limit = p.limit.map_or(MAX_HITS, |l| (l as usize).clamp(1, MAX_HITS));
                let a = self.archive(&p.archive).await?;
                let hits = blocking(move || a.search_titles(&p.text, limit))
                    .await?
                    .map_err(|e| error(code::UNREADABLE, e.to_string()))?;
                let hits = hits.into_iter().map(|h| ZimHit { title: h.title, path: h.path }).collect();
                Ok(to_value(ZimSearchResult { hits }))
            }
            method::RANDOM => {
                let p: ArchiveParams = parse(params)?;
                let a = self.archive(&p.archive).await?;
                let pick = random();
                let found = blocking(move || a.article_at(pick).map(|e| e.map(|e| hit(&a, e))))
                    .await?
                    .map_err(|e| error(code::UNREADABLE, e.to_string()))?;
                found.map(to_value).ok_or_else(|| error(code::NOT_FOUND, "the archive has no articles"))
            }
            method::ARTICLE => {
                let p: ArticleParams = parse(params)?;
                if p.path.as_ref().is_some_and(|s| s.len() > MAX_TEXT)
                    || p.from.as_ref().is_some_and(|s| s.len() > MAX_TEXT)
                {
                    return Err(error(bus_code::BAD_REQUEST, format!("a path is at most {MAX_TEXT} bytes")));
                }
                let a = self.archive(&p.archive).await?;
                let (path, fragment) = match &p.path {
                    Some(link) => {
                        let (path, fragment) = resolve(link, p.from.as_deref());
                        (Some(path), fragment)
                    }
                    None => (None, None),
                };
                let wanted = path.clone();
                let read = blocking(move || -> Result<Option<Read>, String> {
                    let entry = match &wanted {
                        Some(p) => a.get_by_path(p),
                        None => a.main_entry(),
                    }
                    .map_err(|e| e.to_string())?;
                    let Some(entry) = entry else { return Ok(None) };
                    let (bytes, mime) = a.read_content(&entry).map_err(|e| e.to_string())?;
                    let path = a.url_path(&entry);
                    Ok(Some((entry, path, bytes, mime)))
                })
                .await?
                .map_err(|e| error(code::UNREADABLE, e))?;
                let Some((entry, path, bytes, mime)) = read else {
                    let what = path.map_or("no main page".to_owned(), |p| format!("no article {p:?}"));
                    return Err(error(code::NOT_FOUND, format!("{} has {what}", p.archive)));
                };
                if !mime.starts_with("text/html") {
                    return Err(error(code::UNREADABLE, format!("{path} isn't a page ({mime})")));
                }
                let tree = self.tree.clone();
                let html_tree =
                    blocking(move || tree(&bytes)).await?.map_err(|e| error(code::UNREADABLE, e))?;
                Ok(to_value(Article { path, title: entry.title, fragment, html_tree }))
            }
            other => Err(error(bus_code::BAD_REQUEST, format!("zim has no method {other:?}"))),
        }
    }
}

/// Run `f` off the bus's thread.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, BusError> {
    tokio::task::spawn_blocking(f).await.map_err(|e| error(code::UNREADABLE, format!("reading stopped: {e}")))
}

fn hit(a: &Archive, e: Entry) -> ZimHit {
    ZimHit { path: a.url_path(&e), title: e.title }
}

/// A number to pick a random article by.
fn random() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos(),
    );
    h.finish()
}

/// Whether `id` can name an archive: a file's name (no folders), ending `.zim`.
pub fn valid_id(id: &str) -> bool {
    id.len() <= 255
        && id.to_ascii_lowercase().ends_with(".zim")
        && !id.starts_with('.')
        && !id.contains(['/', '\\', '\0'])
}

/// The archives in `dir`, by title. One that can't be read is left out.
pub fn list(dir: &Path) -> Vec<ArchiveInfo> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<ArchiveInfo> = entries
        .flatten()
        .filter_map(|e| {
            let id = e.file_name().to_str()?.to_owned();
            if !valid_id(&id) {
                return None;
            }
            // Following links: an archive may be one, to a file on a bigger disk.
            let bytes = std::fs::metadata(e.path()).ok().filter(|m| m.is_file())?.len();
            match info(&e.path(), &id, bytes) {
                Ok(i) => Some(i),
                Err(why) => {
                    log::warn!("zimd: can't read {id}: {why}");
                    None
                }
            }
        })
        .collect();
    out.sort_by(|a, b| (a.title.to_lowercase(), &a.id).cmp(&(b.title.to_lowercase(), &b.id)));
    out
}

fn info(path: &Path, id: &str, bytes: u64) -> zim::Result<ArchiveInfo> {
    let a = Archive::open(path)?;
    let m = a.metadata()?;
    let some = |s: Option<String>| s.filter(|s| !s.is_empty());
    Ok(ArchiveInfo {
        id: id.to_owned(),
        title: some(m.title).unwrap_or_else(|| id.trim_end_matches(".zim").to_owned()),
        description: some(m.description),
        language: some(m.language),
        date: some(m.date),
        articles: a.article_count()?,
        bytes,
    })
}

/// A link as an article wrote it, on the article at `from`: the path it names,
/// percent-decoded, `.` and `..` resolved, and its fragment, if any. A link to
/// only a fragment names `from` itself.
pub fn resolve(link: &str, from: Option<&str>) -> (String, Option<String>) {
    let (link, fragment) = match link.split_once('#') {
        Some((l, f)) => (l, Some(decode(f)).filter(|f| !f.is_empty())),
        None => (link, None),
    };
    let link = link.split('?').next().unwrap_or("");
    let from = from.unwrap_or("");
    let joined = if link.is_empty() {
        from.to_owned()
    } else if let Some(abs) = link.strip_prefix('/') {
        abs.to_owned()
    } else {
        match from.rsplit_once('/') {
            Some((dir, _)) => format!("{dir}/{link}"),
            None => link.to_owned(),
        }
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in joined.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    (decode(&parts.join("/")), fragment)
}

/// `s` with its `%XX` escapes decoded (as UTF-8, lossily).
fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Serve on `bus`, which must already have claimed `zim`, until it closes.
/// Call it inside a [`tokio::task::LocalSet`].
pub async fn serve(bus: Client, zimd: Zimd) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    let zimd = Rc::new(zimd);
    while let Some(incoming) = requests.next().await {
        if let Incoming::Request { id, method, params, .. } = incoming {
            let (z, bus) = (zimd.clone(), bus.clone());
            tokio::task::spawn_local(async move {
                let answer = z.handle(&method, params).await;
                let _ = bus.respond(id, answer).await;
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
