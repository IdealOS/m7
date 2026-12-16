//! Bringing an offsite backup back (#146): download it, check every piece against its
//! SHA-256, and rebuild the database and blobs in a directory of their own
//! ([`restore`]). [`test`] does that in a scratch directory and compares the result
//! with the live database, which nothing here writes to: a backup is only proven by a
//! restore.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use backup_crypto::{ObjectKind, VaultKey, decrypt};
use db::export::{DocParts, Reader};
use db::import::{Compared, compare};
use protocol::backup::OffsiteTested;

use super::client::Client;
use super::format::{At, BlobEntry, FORMAT, Manifest, Piece, VERSION};
use super::run::{Progress, Source};
use super::{Error, Result};

/// The file a backup's password vault is restored to, still sealed.
pub const PASSWORDS: &str = "passwords.json";
/// Who a restored document's first change set is by.
const ORIGIN: &str = "service:backup";
/// The biggest object or manifest taken from the server: a pack may end with one big
/// document, and a manifest with mail in lists hundreds of thousands.
const MOST: u64 = 512 << 20;
/// What a restore leaves free on the disk, so it can't be what fills it.
const LEAVE_FREE: u64 = 512 << 20;
/// How many problems a test names, of however many it counts.
const NAMED: usize = 20;

/// A backup brought back into a directory.
pub struct Restored {
    pub manifest: Manifest,
    pub store: db::Store,
    /// Bytes downloaded, as they were on the server (encrypted).
    pub downloaded: u64,
    /// Documents that couldn't be put in, and why.
    pub refused: Vec<String>,
}

/// The name of the newest backup of device `device` on the server.
pub fn newest(client: &Client, device: &str) -> Result<Option<String>> {
    let prefix = format!("snapshot-{device}-");
    let taken = |name: &str| name.strip_prefix(&prefix)?.parse::<i64>().ok();
    let names = client.list("manifests")?.into_iter().map(|m| m.name);
    Ok(names.filter_map(|n| Some((taken(&n)?, n))).max().map(|(_, n)| n))
}

/// Rebuild backup `name` in `dir`, which mustn't exist: `idealos.db`, `blobs/`, and
/// [`PASSWORDS`] if it has them.
/// Left half done if it fails, for the caller to delete.
pub fn restore(
    vault: &VaultKey,
    client: &Client,
    name: &str,
    dir: &Path,
    progress: Progress,
) -> Result<Restored> {
    let mut downloaded = 0;
    let plain = fetch(vault, client, "manifests", ObjectKind::Manifest, name, &mut downloaded)?;
    let manifest: Manifest =
        serde_json::from_slice(&plain).map_err(|e| damaged(name, format!("backup {name}: {e}")))?;
    drop(plain);
    if manifest.format != FORMAT || manifest.version != VERSION {
        return Err(Error::Local(format!(
            "backup {name} is {} version {}, which this build can't read",
            manifest.format, manifest.version
        )));
    }

    let docs: u64 = manifest.docs.iter().flat_map(|d| &d.pieces).map(|p| p.len).sum();
    let blobs: u64 = manifest.blobs.iter().map(|b| b.size).sum();
    let total = docs + blobs;
    if dir.exists() {
        return Err(Error::Local(format!("{} is there already", dir.display())));
    }
    std::fs::create_dir_all(dir).map_err(|e| io(dir, e))?;
    // The packs are kept until the end, and a document is stored with its JSON copy,
    // search words and indexes.
    let needs = blobs + docs * 4 + LEAVE_FREE;
    if let Some((_, free)) = crate::drives::space(dir)
        && free < needs
    {
        return Err(Error::Local(format!(
            "not enough room to restore: it needs {} MB free, and {} MB is",
            needs >> 20,
            free >> 20
        )));
    }

    let mut pieces = Pieces {
        vault,
        client,
        packs: &manifest.packs,
        dir: dir.join("packs"),
        open: HashMap::new(),
        downloaded,
    };
    std::fs::create_dir_all(&pieces.dir).map_err(|e| io(&pieces.dir, e))?;
    let local = |e: db::Error| Error::Local(format!("rebuilding the database: {e}"));
    let mut store = db::Store::open(&dir.join("idealos.db")).map_err(local)?;
    let files = db::Blobs::new(dir.join("blobs")).map_err(local)?;
    let mut done = 0;
    progress(0, total);

    // Blobs first: a document can't refer to one that isn't there.
    for b in &manifest.blobs {
        write_blob(&files, &mut pieces, b)?;
        store.add_blob(&b.hash, b.size).map_err(local)?;
        done += b.size;
        progress(done, total);
    }
    let (mut set, mut refused) = (None, Vec::new());
    for d in &manifest.docs {
        let mut parts = Vec::with_capacity(d.pieces.len());
        for p in &d.pieces {
            parts.push(pieces.get(p)?);
            done += p.len;
        }
        if parts.is_empty() {
            refused.push(format!("{} {}: the backup holds nothing of it", d.doc_type, d.id));
            continue;
        }
        let changes = parts.split_off(1);
        let parts = DocParts {
            id: d.id.clone(),
            doc_type: d.doc_type.clone(),
            created: d.created,
            updated: d.updated,
            creator: d.creator.clone(),
            snapshot: parts.remove(0),
            changes,
        };
        match store.restore_doc(&parts, ORIGIN, set) {
            Ok(s) => set = Some(s),
            // One bad document mustn't cost the rest.
            Err(e @ (db::Error::Invalid(_) | db::Error::Loro(_))) => {
                refused.push(format!("{} {}: {e}", d.doc_type, d.id))
            }
            Err(e) => return Err(local(e)),
        }
        progress(done, total);
    }
    if let Some(p) = &manifest.passwords {
        let sealed = pieces.get(p)?;
        if let Err(e) = passwordsd::backup::Sealed::from_bytes(&sealed) {
            refused.push(format!("saved passwords: {e}"));
        }
        let path = dir.join(PASSWORDS);
        std::fs::write(&path, &sealed).map_err(|e| io(&path, e))?;
    }
    let (packs, downloaded) = (pieces.dir.clone(), pieces.downloaded);
    drop(pieces);
    std::fs::remove_dir_all(&packs).map_err(|e| io(&packs, e))?;
    Ok(Restored { manifest, store, downloaded, refused })
}

/// Where a test restores to.
pub struct Scratch<'a> {
    pub dir: &'a Path,
    /// Leave what was restored there, rather than delete it once compared.
    pub keep: bool,
}

/// Restore the newest backup of `device` into `scratch` (replacing what an earlier test
/// left there) and compare it with the live database and blobs at `live`. Also returns
/// the object that kept it from being restored, if one did.
pub fn test(
    vault: &VaultKey,
    client: &Client,
    device: &str,
    live: &Source,
    scratch: Scratch,
    now: i64,
    progress: Progress,
) -> Result<(OffsiteTested, Option<String>)> {
    let Scratch { dir, keep } = scratch;
    let _ = remove(dir);
    let result = (|| {
        let name = newest(client, device)?
            .ok_or_else(|| Error::Local("there's no backup of this device on the server yet".into()))?;
        let restored = match restore(vault, client, &name, dir, progress) {
            // It can't all be brought back: the worst a test can find.
            Err(Error::Damaged { object, why }) => {
                let report = OffsiteTested {
                    taken: name.rsplit('-').next().and_then(|t| t.parse().ok()).unwrap_or(0),
                    name,
                    tested: now,
                    docs: 0,
                    blobs: 0,
                    bytes_downloaded: 0,
                    same: 0,
                    changed_since: 0,
                    added_since: 0,
                    deleted_since: 0,
                    problem_count: 1,
                    problems: vec![why],
                };
                return Ok((report, Some(object).filter(|o| !o.is_empty())));
            }
            other => other?,
        };
        let local = |e: db::Error| Error::Local(format!("comparing with the live database: {e}"));
        let m = &restored.manifest;
        let Compared { same, changed_since, added_since, deleted_since, different, missing } =
            Reader::open(live.db)
                .and_then(|mut r| r.read(|r| compare(r, &restored.store, &m.left_out, m.taken)))
                .map_err(local)?;
        let mut problems = restored.refused.clone();
        // A refused document is missing too: said once, with why.
        let unsaid = missing.iter().filter(|id| !restored.refused.iter().any(|r| r.contains(id.as_str())));
        problems.extend(unsaid.map(|id| format!("{id}: not in the backup")));
        problems.extend(different.iter().map(|id| format!("{id}: not as it is on this device")));
        let problem_count = problems.len() as u64;
        problems.truncate(NAMED);
        let report = OffsiteTested {
            name,
            taken: m.taken,
            tested: now,
            docs: m.docs.len() as u64,
            blobs: m.blobs.len() as u64,
            bytes_downloaded: restored.downloaded,
            same,
            changed_since,
            added_since,
            deleted_since,
            problem_count,
            problems,
        };
        Ok((report, None))
    })();
    if !keep || result.is_err() {
        let removed = remove(dir);
        if result.is_ok() {
            removed?;
        }
    }
    result
}

fn remove(dir: &Path) -> Result<()> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(io(dir, e)),
        _ => Ok(()),
    }
}

/// The backup's pieces, read from the server. Packs are downloaded once each and kept,
/// decrypted, in a directory beside the database being rebuilt: documents use them in
/// any order, and together they may not fit in memory.
struct Pieces<'a> {
    vault: &'a VaultKey,
    client: &'a Client,
    packs: &'a [String],
    dir: PathBuf,
    open: HashMap<u32, File>,
    downloaded: u64,
}

impl Pieces<'_> {
    /// A piece's bytes, checked against its name.
    fn get(&mut self, piece: &Piece) -> Result<Vec<u8>> {
        let bytes = match &piece.at {
            At::Alone { object } => {
                fetch(self.vault, self.client, "objects", ObjectKind::Blob, object, &mut self.downloaded)?
            }
            At::Packed { pack, offset } => {
                if !self.open.contains_key(pack) {
                    let file = self.download(*pack)?;
                    self.open.insert(*pack, file);
                }
                let file = self.open.get_mut(pack).expect("just put there");
                let mut bytes = Vec::new();
                file.seek(SeekFrom::Start(*offset))
                    .and_then(|_| file.take(piece.len).read_to_end(&mut bytes))
                    .map_err(|e| io(&self.dir, e))?;
                bytes
            }
        };
        if protocol::sha256::hex(&bytes) != piece.sha256 {
            let object = match &piece.at {
                At::Alone { object } => object,
                At::Packed { pack, .. } => &self.packs[*pack as usize],
            };
            return Err(damaged(object, format!("piece {} of the backup is damaged", piece.sha256)));
        }
        Ok(bytes)
    }

    fn download(&mut self, pack: u32) -> Result<File> {
        let name = self
            .packs
            .get(pack as usize)
            .ok_or_else(|| damaged("", format!("the backup names pack {pack}, which it doesn't list")))?;
        let plain = fetch(self.vault, self.client, "objects", ObjectKind::Pack, name, &mut self.downloaded)?;
        let path = self.dir.join(pack.to_string());
        std::fs::write(&path, &plain).and_then(|()| File::open(&path)).map_err(|e| io(&path, e))
    }
}

/// Rebuild one blob from its pieces, a piece at a time.
fn write_blob(files: &db::Blobs, pieces: &mut Pieces, blob: &BlobEntry) -> Result<()> {
    struct Joined<'a, 'b> {
        left: std::slice::Iter<'a, Piece>,
        pieces: &'a mut Pieces<'b>,
        now: std::io::Cursor<Vec<u8>>,
        error: Option<Error>,
    }
    impl Read for Joined<'_, '_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            loop {
                let n = self.now.read(buf)?;
                if n > 0 || buf.is_empty() {
                    return Ok(n);
                }
                let Some(next) = self.left.next() else { return Ok(0) };
                match self.pieces.get(next) {
                    Ok(bytes) => self.now = std::io::Cursor::new(bytes),
                    Err(e) => {
                        let said = std::io::Error::other(e.to_string());
                        self.error = Some(e);
                        return Err(said);
                    }
                }
            }
        }
    }
    let mut from =
        Joined { left: blob.pieces.iter(), pieces, now: std::io::Cursor::new(Vec::new()), error: None };
    let written = files.write(&mut from, blob.size);
    if let Some(e) = from.error {
        return Err(e);
    }
    let (hash, size) = written.map_err(|e| Error::Local(format!("blob {}: {e}", blob.hash)))?;
    if hash != blob.hash || size != blob.size {
        return Err(damaged("", format!("blob {} came back as something else", blob.hash)));
    }
    Ok(())
}

/// Download and decrypt one object or manifest.
pub(super) fn fetch(
    vault: &VaultKey,
    client: &Client,
    kind: &str,
    object: ObjectKind,
    name: &str,
    downloaded: &mut u64,
) -> Result<Vec<u8>> {
    let sealed = client
        .get(kind, name, MOST)?
        .ok_or_else(|| damaged(name, format!("{name}, part of the backup, isn't on the server")))?;
    *downloaded += sealed.len() as u64;
    let mut plain = Vec::with_capacity(sealed.len());
    decrypt(vault, object, name, &sealed[..], &mut plain)
        .map_err(|e| damaged(name, format!("{name} didn't decrypt: {e}")))?;
    Ok(plain)
}

fn damaged(object: &str, why: String) -> Error {
    Error::Damaged { object: object.to_owned(), why }
}

fn io(path: &Path, e: std::io::Error) -> Error {
    Error::Local(format!("{}: {e}", path.display()))
}
