//! Objects and manifests on disk, and each vault's usage.
//!
//! ```text
//! DATA/vaults/<vault>/objects/<first two hex digits>/<name>   packs and blobs
//! DATA/vaults/<vault>/manifests/<name>                        snapshot manifests
//! DATA/vaults/<vault>/removals/                               objects to go (see `removals`)
//! DATA/tmp/                                                    uploads in progress
//! ```
//!
//! The server never reads what it stores: names and bytes come from the device,
//! encrypted (#145). An upload goes to `tmp/` and is put in place with a hard link,
//! which fails if the name is taken, so no upload ever overwrites, even with two
//! racing; an interrupted upload leaves only a temporary file, removed at once
//! or at the next start.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Named by the device's keyed hash: 64 hex digits. Not listed often.
    Object,
    /// A snapshot's page list: any short name the device picks, listed to restore.
    Manifest,
}

impl Kind {
    pub fn valid_name(self, name: &str) -> bool {
        match self {
            Kind::Object => crate::auth::is_sha256_hex(name),
            Kind::Manifest => {
                (1..=128).contains(&name.len())
                    && !name.starts_with('.')
                    && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            }
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Object => "object",
            Kind::Manifest => "manifest",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub bytes: u64,
    pub objects: u64,
    pub manifests: u64,
    /// Bytes of uploads in progress, counted against the quota until they finish.
    pub reserved: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Entry {
    pub name: String,
    pub size: u64,
    /// Unix seconds.
    pub stored: u64,
}

pub struct Store {
    root: PathBuf,
    usage: Mutex<HashMap<String, Usage>>,
}

/// An upload's claim on its vault's quota. Dropped without [`Reservation::commit`] (an
/// upload that failed, or one that found the name taken), it gives the bytes back.
pub struct Reservation<'a> {
    store: &'a Store,
    vault: String,
    bytes: u64,
    kind: Kind,
    committed: bool,
}

impl Reservation<'_> {
    pub fn commit(mut self) {
        self.committed = true;
        let mut usage = self.store.usage.lock().unwrap_or_else(|e| e.into_inner());
        let usage = usage.entry(self.vault.clone()).or_default();
        usage.reserved -= self.bytes;
        usage.bytes += self.bytes;
        match self.kind {
            Kind::Object => usage.objects += 1,
            Kind::Manifest => usage.manifests += 1,
        }
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if !self.committed {
            let mut usage = self.store.usage.lock().unwrap_or_else(|e| e.into_inner());
            usage.entry(self.vault.clone()).or_default().reserved -= self.bytes;
        }
    }
}

/// A temporary upload file, removed when dropped unless put in place.
pub struct TmpFile {
    path: PathBuf,
}

impl TmpFile {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TmpFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

impl Store {
    /// Open (creating) the store under `root`, clear out interrupted uploads, and count
    /// what each vault holds.
    pub fn open(root: &Path) -> io::Result<Store> {
        fs::create_dir_all(root.join("vaults"))?;
        let tmp = root.join("tmp");
        if tmp.exists() {
            fs::remove_dir_all(&tmp)?;
        }
        fs::create_dir_all(&tmp)?;
        let mut usage = HashMap::new();
        for vault in fs::read_dir(root.join("vaults"))? {
            let vault = vault?;
            if vault.file_type()?.is_dir() {
                let name = vault.file_name().to_string_lossy().into_owned();
                usage.insert(name, count(&vault.path())?);
            }
        }
        Ok(Store { root: root.to_path_buf(), usage: Mutex::new(usage) })
    }

    pub fn path(&self, vault: &str, kind: Kind, name: &str) -> PathBuf {
        let vault = self.root.join("vaults").join(vault);
        match kind {
            Kind::Object => vault.join("objects").join(&name[..2]).join(name),
            Kind::Manifest => vault.join("manifests").join(name),
        }
    }

    pub fn usage(&self, vault: &str) -> Usage {
        self.usage.lock().unwrap_or_else(|e| e.into_inner()).get(vault).copied().unwrap_or_default()
    }

    /// The stored size of an object or manifest, if it's there.
    pub fn size(&self, vault: &str, kind: Kind, name: &str) -> io::Result<Option<u64>> {
        match fs::metadata(self.path(vault, kind, name)) {
            Ok(meta) => Ok(Some(meta.len())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Claim `bytes` of `vault`'s quota for an upload, or say how much is in use.
    pub fn reserve(&self, vault: &str, kind: Kind, bytes: u64, quota: u64) -> Result<Reservation<'_>, Usage> {
        let mut usage = self.usage.lock().unwrap_or_else(|e| e.into_inner());
        let usage = usage.entry(vault.to_string()).or_default();
        if usage.bytes + usage.reserved + bytes > quota {
            return Err(*usage);
        }
        usage.reserved += bytes;
        Ok(Reservation { store: self, vault: vault.to_string(), bytes, kind, committed: false })
    }

    /// A new temporary file for an upload.
    pub fn tmp_file(&self) -> TmpFile {
        TmpFile { path: self.root.join("tmp").join(crate::registry::new_id()) }
    }

    /// Put a finished, synced upload in place. False if the name was taken meanwhile:
    /// what's there stays, and the upload is dropped.
    pub fn put_in_place(&self, tmp: TmpFile, vault: &str, kind: Kind, name: &str) -> io::Result<bool> {
        let target = self.path(vault, kind, name);
        let dir = target.parent().expect("objects live in a directory");
        fs::create_dir_all(dir)?;
        match fs::hard_link(tmp.path(), &target) {
            Ok(()) => {
                File::open(dir)?.sync_all()?;
                Ok(true)
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(e),
        } // `tmp` is removed as it drops
    }

    /// Put the file `with` in the place of object `name`, which is the same size. Nothing
    /// happens if the object isn't there, or `with` has been moved there already.
    pub fn replace(&self, vault: &str, name: &str, with: &Path) -> io::Result<()> {
        let path = self.path(vault, Kind::Object, name);
        if !path.exists() {
            return match fs::remove_file(with) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        match fs::rename(with, &path) {
            Ok(()) => File::open(path.parent().expect("objects live in a directory"))?.sync_all(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// The vaults that hold anything.
    pub fn vaults(&self) -> io::Result<Vec<String>> {
        read_dir_sorted(&self.root.join("vaults"))
    }

    /// Delete an object or manifest; its size, or None if it wasn't there.
    pub fn delete(&self, vault: &str, kind: Kind, name: &str) -> io::Result<Option<u64>> {
        let path = self.path(vault, kind, name);
        let size = match fs::metadata(&path) {
            Ok(meta) => meta.len(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None), // deleted meanwhile
            Err(e) => return Err(e),
        }
        let mut usage = self.usage.lock().unwrap_or_else(|e| e.into_inner());
        let usage = usage.entry(vault.to_string()).or_default();
        usage.bytes = usage.bytes.saturating_sub(size);
        match kind {
            Kind::Object => usage.objects = usage.objects.saturating_sub(1),
            Kind::Manifest => usage.manifests = usage.manifests.saturating_sub(1),
        }
        Ok(Some(size))
    }

    /// Up to `limit` names after `after`, in order, and the name to continue from if
    /// there are more.
    pub fn list(
        &self,
        vault: &str,
        kind: Kind,
        after: Option<&str>,
        limit: usize,
    ) -> io::Result<(Vec<Entry>, Option<String>)> {
        let base = self.root.join("vaults").join(vault).join(match kind {
            Kind::Object => "objects",
            Kind::Manifest => "manifests",
        });
        let mut files = Vec::new();
        match kind {
            Kind::Object => {
                for dir in read_dir_sorted(&base)? {
                    let names = read_dir_sorted(&base.join(&dir))?.into_iter();
                    // Only valid names (which have the two-digit prefix) under their prefix.
                    files.extend(
                        names
                            .filter(|name| kind.valid_name(name) && name[..2] == dir)
                            .map(|name| (base.join(&dir), name)),
                    );
                }
            }
            Kind::Manifest => {
                files.extend(read_dir_sorted(&base)?.into_iter().map(|name| (base.clone(), name)))
            }
        }
        files.retain(|(_, name)| kind.valid_name(name) && after.is_none_or(|after| name.as_str() > after));
        files.sort_by(|a, b| a.1.cmp(&b.1));
        let more = files.len() > limit;
        files.truncate(limit);
        let mut entries = Vec::with_capacity(files.len());
        for (dir, name) in files {
            let meta = match fs::metadata(dir.join(&name)) {
                Ok(meta) => meta,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue, // deleted meanwhile
                Err(e) => return Err(e),
            };
            let stored = meta.modified()?.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            entries.push(Entry { name, size: meta.len(), stored });
        }
        let next = if more { entries.last().map(|e| e.name.clone()) } else { None };
        Ok((entries, next))
    }
}

fn read_dir_sorted(dir: &Path) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    match fs::read_dir(dir) {
        Ok(entries) => {
            for entry in entries {
                names.push(entry?.file_name().to_string_lossy().into_owned());
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    names.sort();
    Ok(names)
}

fn count(vault: &Path) -> io::Result<Usage> {
    let mut usage = Usage::default();
    let objects = vault.join("objects");
    for dir in read_dir_sorted(&objects)? {
        for name in read_dir_sorted(&objects.join(&dir))? {
            usage.bytes += fs::metadata(objects.join(&dir).join(name))?.len();
            usage.objects += 1;
        }
    }
    let manifests = vault.join("manifests");
    for name in read_dir_sorted(&manifests)? {
        usage.bytes += fs::metadata(manifests.join(name))?.len();
        usage.manifests += 1;
    }
    Ok(usage)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_names_are_plain() {
        for good in ["2026-12-06T10-00-00Z", "pi.snap", "a"] {
            assert!(Kind::Manifest.valid_name(good), "{good}");
        }
        for bad in ["", ".hidden", "../x", "a/b", "a b", &"x".repeat(129)] {
            assert!(!Kind::Manifest.valid_name(bad), "{bad}");
        }
        assert!(!Kind::Object.valid_name("ABCD"));
    }

    #[test]
    fn quota_counts_uploads_in_progress() {
        let dir = std::env::temp_dir().join(format!("backup-store-{}", crate::registry::new_id()));
        let store = Store::open(&dir).unwrap();
        let first = store.reserve("v", Kind::Object, 60, 100).unwrap();
        assert_eq!(store.reserve("v", Kind::Object, 50, 100).err().map(|u| u.reserved), Some(60));
        drop(first);
        let second = store.reserve("v", Kind::Object, 50, 100).unwrap();
        second.commit();
        assert_eq!(store.usage("v"), Usage { bytes: 50, objects: 1, manifests: 0, reserved: 0 });
        fs::remove_dir_all(&dir).unwrap();
    }
}
