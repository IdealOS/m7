//! A minimal, thread-safe ZIM reader.
//!
//! Spec: https://wiki.openzim.org/wiki/ZIM_file_format. Format details were
//! checked against libzim, the reference implementation.
//!
//! ZIM files can be 100+ GB, so opening one reads only the header and the MIME
//! list. Everything else is read on demand with positioned reads (see
//! [`file`]), and decompressed clusters are kept in a small LRU cache.
//!
//! An [`Archive`] is `Send + Sync`: share it as `Arc<Archive>`.

pub mod cache;
pub mod cluster;
pub mod dirent;
pub mod error;
mod file;
pub mod header;
pub mod write;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use cache::LruCache;
use cluster::Cluster;
use dirent::{Dirent, DirentKind};
use error::corrupt;
pub use error::{Error, Result};
use file::ZimFile;
use header::Header;

/// How many decompressed clusters to keep. Typical clusters are 1–2 MB.
pub const DEFAULT_CLUSTER_CACHE: usize = 16;
/// Redirect chains longer than this are treated as loops.
const MAX_REDIRECTS: usize = 32;
/// Title search keeps at most this many capitalizations of the prefix.
const MAX_SPELLINGS: usize = 16;
/// Most dirents fit in this; longer ones are retried with a bigger buffer.
const DIRENT_GUESS: usize = 256;
/// How many entries [`Archive::article_at`] looks at for an article.
const MAX_PICKS: u32 = 256;

/// Which namespace layout a file uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// Before minor version 1: articles in `A/`, images in `I/`, other files in `-/`.
    OldNamespaces,
    /// Minor version 1 and later: all content in `C/`.
    NewNamespaces,
}

/// A directory entry, as returned to callers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub index: u32,
    pub namespace: char,
    /// The path within its namespace, without the namespace prefix.
    pub path: String,
    pub title: String,
    /// The entry this redirects to, if it is a redirect.
    pub redirect_target: Option<u32>,
    kind: DirentKind,
}

impl Entry {
    pub fn is_redirect(&self) -> bool {
        self.redirect_target.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub title: String,
    /// The path to request from [`Archive::get_by_path`] (see [`Archive::url_path`]).
    pub path: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Metadata {
    pub title: Option<String>,
    pub description: Option<String>,
    pub language: Option<String>,
    pub creator: Option<String>,
    pub publisher: Option<String>,
    pub date: Option<String>,
    pub name: Option<String>,
}

/// Where the title-ordered list of entry indexes lives.
enum TitleIndex {
    /// An array of little-endian `u32`s in the file: the header's title pointer
    /// list, or the v1 listing when it is stored in an uncompressed cluster.
    InFile {
        offset: u64,
        count: u32,
        articles_only: bool,
    },
    /// The v1 listing, loaded from a compressed cluster.
    InMemory(Vec<u32>),
    None,
}

pub struct Archive {
    path: PathBuf,
    file: ZimFile,
    header: Header,
    mime_types: Vec<String>,
    layout: Layout,
    title_index: TitleIndex,
    clusters: Mutex<LruCache<u32, Arc<Cluster>>>,
}

impl std::fmt::Debug for Archive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Archive")
            .field("path", &self.path)
            .field("layout", &self.layout)
            .field("entries", &self.header.entry_count)
            .finish_non_exhaustive()
    }
}

impl Archive {
    pub fn open(path: impl AsRef<Path>) -> Result<Archive> {
        Self::open_with_cache(path, DEFAULT_CLUSTER_CACHE)
    }

    pub fn open_with_cache(path: impl AsRef<Path>, cache_clusters: usize) -> Result<Archive> {
        let path = path.as_ref().to_path_buf();
        let file = ZimFile::open(&path)?;
        let header = Header::parse(&file.read_up_to(0, header::SIZE)?)?;
        header.validate(file.len())?;

        let mime_bytes = file.read_vec(header.mime_list_pos, header.mime_list_max_len(file.len()))?;
        let mime_types = header::parse_mime_list(&mime_bytes)?;

        let layout =
            if header.uses_new_namespace_scheme() { Layout::NewNamespaces } else { Layout::OldNamespaces };

        let mut archive = Archive {
            path,
            file,
            header,
            mime_types,
            layout,
            title_index: TitleIndex::None,
            clusters: Mutex::new(LruCache::new(cache_clusters.max(1))),
        };
        archive.title_index = archive.load_title_index()?;
        Ok(archive)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn header(&self) -> &Header {
        &self.header
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    /// The archive's UUID as 32 lowercase hex characters.
    pub fn uuid_hex(&self) -> String {
        self.header.uuid_hex()
    }

    pub fn entry_count(&self) -> u32 {
        self.header.entry_count
    }

    /// The number of articles (front-page entries), as Kiwix counts them.
    pub fn article_count(&self) -> Result<u32> {
        match &self.title_index {
            TitleIndex::InFile { count, articles_only: true, .. } => Ok(*count),
            TitleIndex::InMemory(list) => Ok(list.len() as u32),
            _ => {
                let ns = self.content_namespace();
                Ok(self.namespace_end(ns)? - self.namespace_start(ns)?)
            }
        }
    }

    // ---- Entries ------------------------------------------------------------

    /// Reads the entry at `index` in path order.
    pub fn entry_at(&self, index: u32) -> Result<Entry> {
        if index >= self.header.entry_count {
            return Err(corrupt(format!("entry index {index} is out of range")));
        }
        let ptr = self.file.read_u64(self.header.path_ptr_pos + 8 * index as u64)?;
        let d = self.read_dirent(ptr)?;
        Ok(Entry {
            index,
            namespace: d.namespace,
            title: d.title().to_string(),
            redirect_target: match d.kind {
                DirentKind::Redirect { target } => Some(target),
                _ => None,
            },
            path: d.path,
            kind: d.kind,
        })
    }

    fn read_dirent(&self, offset: u64) -> Result<Dirent> {
        let mut len = DIRENT_GUESS;
        loop {
            let buf = self.file.read_up_to(offset, len)?;
            if let Some(d) = Dirent::parse(&buf)? {
                return Ok(d);
            }
            if buf.len() < len {
                return Err(Error::Truncated(offset));
            }
            if len >= dirent::MAX_DIRENT_LEN {
                return Err(dirent::too_long());
            }
            len = (len * 4).min(dirent::MAX_DIRENT_LEN);
        }
    }

    /// Follows redirects until it reaches a non-redirect entry.
    pub fn resolve(&self, entry: Entry) -> Result<Entry> {
        let start = entry.index;
        let mut entry = entry;
        for _ in 0..MAX_REDIRECTS {
            match entry.redirect_target {
                Some(target) => entry = self.entry_at(target)?,
                None => return Ok(entry),
            }
        }
        Err(Error::RedirectLoop(start))
    }

    /// Exact lookup of `(namespace, path)` with a binary search over the path pointer list.
    pub fn find(&self, namespace: char, path: &str) -> Result<Option<Entry>> {
        let i = self.lower_bound_path(namespace, path)?;
        if i < self.header.entry_count {
            let e = self.entry_at(i)?;
            if e.namespace == namespace && e.path == path {
                return Ok(Some(e));
            }
        }
        Ok(None)
    }

    /// Finds an entry by URL path, without following redirects.
    ///
    /// Accepts both plain paths (`Moon`, resolved in the content namespace)
    /// and namespaced ones (`A/Moon`, `I/logo.png`, `M/Title`), so relative
    /// links resolve for either layout.
    pub fn find_by_path(&self, path: &str) -> Result<Option<Entry>> {
        let path = path.trim_start_matches('/');
        let namespaced = split_namespace(path);
        match self.layout {
            Layout::NewNamespaces => {
                if let Some(e) = self.find('C', path)? {
                    return Ok(Some(e));
                }
                if let Some((ns, rest)) = namespaced {
                    return self.find(ns, rest);
                }
                Ok(None)
            }
            Layout::OldNamespaces => {
                if let Some((ns, rest)) = namespaced
                    && let Some(e) = self.find(ns, rest)?
                {
                    return Ok(Some(e));
                }
                for ns in ['A', 'I', '-'] {
                    if let Some(e) = self.find(ns, path)? {
                        return Ok(Some(e));
                    }
                }
                Ok(None)
            }
        }
    }

    /// Finds an entry by URL path and follows redirects.
    pub fn get_by_path(&self, path: &str) -> Result<Option<Entry>> {
        match self.find_by_path(path)? {
            Some(e) => Ok(Some(self.resolve(e)?)),
            None => Ok(None),
        }
    }

    /// The main page, with redirects followed.
    pub fn main_entry(&self) -> Result<Option<Entry>> {
        match self.header.main_page {
            Some(i) => Ok(Some(self.resolve(self.entry_at(i)?)?)),
            None => Ok(None),
        }
    }

    /// The path to put in a URL for `entry`, such that [`Archive::find_by_path`]
    /// finds it and relative links inside it resolve.
    ///
    /// New-layout content is served at its bare path (`Moon`); everything else
    /// keeps its namespace (`A/Moon`, `I/logo.png`), because old-layout pages
    /// link to each other with `../I/logo.png`-style relative URLs.
    pub fn url_path(&self, entry: &Entry) -> String {
        if self.layout == Layout::NewNamespaces && entry.namespace == 'C' {
            entry.path.clone()
        } else {
            format!("{}/{}", entry.namespace, entry.path)
        }
    }

    // ---- Content ------------------------------------------------------------

    /// Reads an entry's bytes and MIME type, following redirects first.
    pub fn read_content(&self, entry: &Entry) -> Result<(Vec<u8>, String)> {
        let entry = if entry.is_redirect() { self.resolve(entry.clone())? } else { entry.clone() };
        let DirentKind::Content { mime, cluster, blob } = entry.kind else {
            return Err(corrupt(format!("entry {} has no content", entry.index)));
        };
        let mime = self
            .mime_types
            .get(mime as usize)
            .ok_or_else(|| corrupt(format!("entry {} has an invalid MIME type", entry.index)))?
            .clone();
        let bytes = self.cluster(cluster)?.blob(&self.file, blob)?;
        Ok((bytes, mime))
    }

    fn cluster(&self, index: u32) -> Result<Arc<Cluster>> {
        if let Some(c) = lock(&self.clusters).get(&index) {
            return Ok(c);
        }
        // Decompress without holding the lock, so other threads aren't blocked.
        // Two threads may occasionally decompress the same cluster; that's harmless.
        let (start, end) = self.cluster_range(index)?;
        let cluster = Arc::new(Cluster::read(&self.file, start, end)?);
        lock(&self.clusters).insert(index, cluster.clone());
        Ok(cluster)
    }

    /// The byte range of cluster `index`. Clusters are stored in order, so a
    /// cluster ends where the next one starts; the last one ends at the checksum.
    fn cluster_range(&self, index: u32) -> Result<(u64, u64)> {
        let count = self.header.cluster_count;
        if index >= count {
            return Err(corrupt(format!("cluster {index} is out of range")));
        }
        let ptr = |i: u32| self.file.read_u64(self.header.cluster_ptr_pos + 8 * i as u64);
        let start = ptr(index)?;
        let fallback_end = self.header.checksum_pos.unwrap_or(self.file.len());
        let end = if index + 1 < count { ptr(index + 1)? } else { fallback_end };
        let end = if end > start { end } else { fallback_end };
        if start >= self.file.len() {
            return Err(Error::Truncated(start));
        }
        Ok((start, end.min(self.file.len())))
    }

    // ---- Metadata -----------------------------------------------------------

    /// Reads a metadata value from the `M` namespace as text.
    pub fn metadata_value(&self, name: &str) -> Result<Option<String>> {
        match self.find('M', name)? {
            Some(e) => {
                let (bytes, _) = self.read_content(&e)?;
                Ok(Some(String::from_utf8_lossy(&bytes).trim().to_string()))
            }
            None => Ok(None),
        }
    }

    pub fn metadata(&self) -> Result<Metadata> {
        Ok(Metadata {
            title: self.metadata_value("Title")?,
            description: self.metadata_value("Description")?,
            language: self.metadata_value("Language")?,
            creator: self.metadata_value("Creator")?,
            publisher: self.metadata_value("Publisher")?,
            date: self.metadata_value("Date")?,
            name: self.metadata_value("Name")?,
        })
    }

    /// The 48×48 icon and its MIME type: `M/Illustration_48x48@1` in newer
    /// files, `-/favicon` in older ones.
    pub fn illustration(&self) -> Result<Option<(Vec<u8>, String)>> {
        for (ns, path) in [('M', "Illustration_48x48@1"), ('-', "favicon"), ('I', "favicon.png")] {
            if let Some(e) = self.find(ns, path)? {
                return self.read_content(&e).map(Some);
            }
        }
        Ok(None)
    }

    // ---- Title search -------------------------------------------------------

    fn load_title_index(&self) -> Result<TitleIndex> {
        // The v1 listing holds only articles, so prefer it when present.
        if self.layout == Layout::NewNamespaces
            && let Some(e) = self.find('X', "listing/titleOrdered/v1")?
            && let DirentKind::Content { cluster, blob, .. } = e.kind
        {
            let c = self.cluster(cluster)?;
            if let Some((offset, len)) = c.blob_file_range(blob)? {
                return Ok(TitleIndex::InFile { offset, count: (len / 4) as u32, articles_only: true });
            }
            let bytes = c.blob(&self.file, blob)?;
            let list = bytes.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect();
            return Ok(TitleIndex::InMemory(list));
        }
        Ok(match self.header.title_ptr_pos {
            Some(offset) => {
                TitleIndex::InFile { offset, count: self.header.entry_count, articles_only: false }
            }
            None => TitleIndex::None,
        })
    }

    fn title_index_len(&self) -> u32 {
        match &self.title_index {
            TitleIndex::InFile { count, .. } => *count,
            TitleIndex::InMemory(list) => list.len() as u32,
            TitleIndex::None => 0,
        }
    }

    fn entry_at_title(&self, i: u32) -> Result<Entry> {
        let index = match &self.title_index {
            TitleIndex::InFile { offset, .. } => self.file.read_u32(offset + 4 * i as u64)?,
            TitleIndex::InMemory(list) => list[i as usize],
            TitleIndex::None => unreachable!("empty title index has no entries"),
        };
        self.entry_at(index)
    }

    /// Case-insensitive title prefix search, returning at most `limit` hits.
    ///
    /// Titles are sorted byte-wise, so case-sensitively, and one binary search
    /// can't find every capitalization of a prefix. Instead we extend the
    /// prefix one character at a time, trying both cases of each character and
    /// keeping only the spellings that some title actually starts with. Every
    /// spelling owns a contiguous range of the index, and each step narrows it,
    /// so `php: array_m` finds `PHP: array_map - Manual` with a few dozen reads.
    pub fn search_titles(&self, prefix: &str, limit: usize) -> Result<Vec<SearchHit>> {
        let prefix = prefix.trim_start();
        if prefix.trim().is_empty() || limit == 0 {
            return Ok(vec![]);
        }
        let ns = self.content_namespace();

        // Start with the whole content namespace, then narrow per character.
        let lo = self.lower_bound_title(0, self.title_index_len(), ns, "")?;
        let hi = self.title_prefix_end(lo, self.title_index_len(), ns, "")?;
        let mut ranges = vec![(String::new(), lo, hi)];
        for ch in prefix.chars() {
            let mut next = Vec::new();
            for (spelling, lo, hi) in &ranges {
                for form in case_forms(ch) {
                    let candidate = format!("{spelling}{form}");
                    let start = self.lower_bound_title(*lo, *hi, ns, &candidate)?;
                    let end = self.title_prefix_end(start, *hi, ns, &candidate)?;
                    if start < end {
                        next.push((candidate, start, end));
                    }
                }
            }
            next.truncate(MAX_SPELLINGS);
            ranges = next;
            if ranges.is_empty() {
                return Ok(vec![]);
            }
        }

        let mut found: Vec<Entry> = Vec::new();
        for (_, lo, hi) in ranges {
            for i in lo..hi.min(lo.saturating_add(limit as u32)) {
                found.push(self.entry_at_title(i)?);
            }
        }
        // Shortest titles first, so an exact match ranks above its longer siblings.
        found.sort_by(|a, b| {
            (a.title.len(), a.title.to_lowercase(), &a.title).cmp(&(
                b.title.len(),
                b.title.to_lowercase(),
                &b.title,
            ))
        });
        found.dedup_by_key(|e| e.index);
        found.truncate(limit);
        Ok(found.into_iter().map(|e| SearchHit { path: self.url_path(&e), title: e.title }).collect())
    }

    /// An article chosen by `pick` (any number, a random one for a random
    /// article): the title listing's entry at `pick`, or if that's a redirect
    /// or not an article, the next one that is. `None` if there are none.
    pub fn article_at(&self, pick: u64) -> Result<Option<Entry>> {
        let len = self.title_index_len();
        if len == 0 {
            return Ok(None);
        }
        let ns = self.content_namespace();
        let start = (pick % len as u64) as u32;
        for step in 0..len.min(MAX_PICKS) {
            let e = self.entry_at_title((start + step) % len)?;
            if e.namespace == ns && !e.is_redirect() && matches!(e.kind, DirentKind::Content { .. }) {
                return Ok(Some(e));
            }
        }
        Ok(None)
    }

    // ---- Binary searches ----------------------------------------------------

    fn content_namespace(&self) -> char {
        match self.layout {
            Layout::NewNamespaces => 'C',
            Layout::OldNamespaces => 'A',
        }
    }

    /// First entry index whose `(namespace, path)` is >= the given key.
    fn lower_bound_path(&self, ns: char, path: &str) -> Result<u32> {
        self.lower_bound(self.header.entry_count, |i| {
            let e = self.entry_at(i)?;
            Ok((e.namespace, e.path.as_str()) < (ns, path))
        })
    }

    fn namespace_start(&self, ns: char) -> Result<u32> {
        self.lower_bound_path(ns, "")
    }

    fn namespace_end(&self, ns: char) -> Result<u32> {
        self.lower_bound(self.header.entry_count, |i| Ok(self.entry_at(i)?.namespace <= ns))
    }

    /// First title-index position in `lo..hi` whose `(namespace, title)` is >= the key.
    fn lower_bound_title(&self, lo: u32, hi: u32, ns: char, title: &str) -> Result<u32> {
        self.lower_bound_in(lo, hi, |i| {
            let e = self.entry_at_title(i)?;
            Ok((e.namespace, e.title.as_str()) < (ns, title))
        })
    }

    /// Given `start` from [`Self::lower_bound_title`], the end of the run of
    /// titles in `ns` that begin with `prefix`. Such titles are contiguous.
    fn title_prefix_end(&self, start: u32, hi: u32, ns: char, prefix: &str) -> Result<u32> {
        self.lower_bound_in(start, hi, |i| {
            let e = self.entry_at_title(i)?;
            Ok(e.namespace == ns && e.title.starts_with(prefix))
        })
    }

    /// Classic lower bound: the first `i` in `0..len` where `is_before(i)` is false.
    fn lower_bound(&self, len: u32, is_before: impl FnMut(u32) -> Result<bool>) -> Result<u32> {
        self.lower_bound_in(0, len, is_before)
    }

    fn lower_bound_in(
        &self,
        mut lo: u32,
        mut hi: u32,
        mut is_before: impl FnMut(u32) -> Result<bool>,
    ) -> Result<u32> {
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if is_before(mid)? {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        Ok(lo)
    }
}

/// Locks a mutex even if another thread panicked while holding it. The cache
/// is always left consistent, so a poisoned lock is safe to reuse.
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Splits `"A/Foo"` into `('A', "Foo")` when the first segment is a single character.
fn split_namespace(path: &str) -> Option<(char, &str)> {
    let mut chars = path.chars();
    let ns = chars.next()?;
    (chars.next()? == '/').then(|| (ns, &path[ns.len_utf8() + 1..]))
}

/// The spellings of `ch` to try: itself, plus its other case if it has one.
fn case_forms(ch: char) -> Vec<String> {
    let mut forms = vec![ch.to_string()];
    for other in [ch.to_lowercase().to_string(), ch.to_uppercase().to_string()] {
        if !forms.contains(&other) {
            forms.push(other);
        }
    }
    forms
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_is_send_and_sync() {
        fn check<T: Send + Sync>() {}
        check::<Archive>();
    }

    #[test]
    fn namespace_split() {
        assert_eq!(split_namespace("A/Moon"), Some(('A', "Moon")));
        assert_eq!(split_namespace("I/m/x.png"), Some(('I', "m/x.png")));
        assert_eq!(split_namespace("Moon"), None);
        assert_eq!(split_namespace("AB/x"), None);
        assert_eq!(split_namespace("A"), None);
    }

    #[test]
    fn case_forms_of_chars() {
        assert_eq!(case_forms('a'), ["a", "A"]);
        assert_eq!(case_forms('A'), ["A", "a"]);
        assert_eq!(case_forms(':'), [":"]);
        assert_eq!(case_forms('ß'), ["ß", "SS"]);
    }
}
