//! Bringing an offsite backup back (#146): download it, check every piece against its
//! SHA-256, and rebuild the database and blobs in a directory of their own
//! ([`restore`]). [`test`] does that in a scratch directory and compares the result
//! with the live database, which nothing here writes to: a backup is only proven by a
//! restore. A test needn't have room for the blobs: each is checked against its hash as
//! it comes, and let go ([`Files::Check`]).

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use backup_crypto::{ObjectKind, VaultKey, decrypt};
use db::export::{DocParts, Reader};
use db::import::{Compared, compare};
use db::sha256::Sha256;
use protocol::backup::OffsiteTested;

use super::client::Client;
use super::files::Parts;
use super::format::{At, BlobEntry, FORMAT, Manifest, Piece, VERSION};
use super::run::{Progress, Source};
use super::state::State;
use super::{Error, Result};

/// The file a backup's password vault is restored to, still sealed.
pub const PASSWORDS: &str = "passwords.json";
/// Who a restored document's first change set is by.
const ORIGIN: &str = "service:backup";
/// The biggest object or manifest taken from the server: a pack may end with one big
/// document, and a manifest with mail in lists hundreds of thousands.
pub(super) const MOST: u64 = 512 << 20;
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
    /// Blobs the user erased from every device since, which the server let go of.
    pub erased: u64,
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

/// What a restore does with the backup's blobs.
pub enum Files<'a> {
    /// Write them to `blobs/`.
    Keep,
    /// Check that each comes back whole, and write none: a few GB of photos and music
    /// needn't fit on the disk a second time.
    Check(Check<'a>),
}

/// A check that can stop and carry on later: at a slow connection's speed it takes
/// hours, and the device may restart or want to back up before it's done.
pub struct Check<'a> {
    /// Where the blobs already checked are kept.
    pub state: &'a mut State,
    /// The time now, and what a blob must have been checked after not to be again (ms
    /// since the epoch).
    pub now: i64,
    pub since: i64,
    /// Set to stop it.
    pub stop: &'a AtomicBool,
}

impl Files<'_> {
    fn go_on(&self) -> Result<()> {
        match self {
            Files::Check(c) if c.stop.load(Ordering::Relaxed) => {
                Err(Error::Local("stopped for a backup; it carries on later".into()))
            }
            _ => Ok(()),
        }
    }
}

/// Rebuild backup `name` in `dir`, which mustn't exist: the database, `blobs/` (if
/// `files` says so), and [`PASSWORDS`] if it has them.
/// Left half done if it fails, for the caller to delete.
pub fn restore(
    vault: &VaultKey,
    client: &Client,
    name: &str,
    dir: &Path,
    files: &mut Files,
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
    // The documents' pieces are kept until the end, and a document is stored with its
    // JSON copy, search words and indexes.
    let kept = if matches!(files, Files::Keep) { blobs } else { 0 };
    let needs = kept + docs * 4 + LEAVE_FREE;
    if let Some((_, free)) = crate::drives::space(dir)
        && free < needs
    {
        return Err(Error::Local(format!(
            "not enough room to restore: it needs {} MB free, and {} MB is",
            needs >> 20,
            free >> 20
        )));
    }

    let spool = dir.join("pieces");
    let later = manifest.docs.iter().flat_map(|d| &d.pieces).chain(&manifest.passwords);
    let mut pieces = Pieces::new(vault, client, &manifest.packs, later, &spool, downloaded)?;
    let local = |e: db::Error| Error::Local(format!("rebuilding the database: {e}"));
    let mut store = db::Store::open(&db::file_in(dir).map_err(|e| io(dir, e))?).map_err(local)?;
    let (blobs, checked) = match files {
        Files::Keep => (Some(db::Blobs::new(dir.join("blobs")).map_err(local)?), HashSet::new()),
        Files::Check(c) => (None, c.state.tested(c.since)?),
    };
    let (mut done, mut erased) = (0, 0);
    progress(0, total);

    // Blobs first: a document can't refer to one that isn't there. Those in one pack
    // together, so it's downloaded once and only the last one is held.
    let mut in_packs: Vec<&BlobEntry> = manifest.blobs.iter().collect();
    in_packs.sort_by_key(|b| b.pieces.first().and_then(Piece::pack));
    for b in in_packs {
        if !checked.contains(&b.hash) {
            files.go_on()?;
            match bring_back(blobs.as_ref(), &mut pieces, b) {
                // Documents that refer to it come back without it.
                Err(Error::Damaged { .. }) if pieces.erased(b)? => {
                    erased += 1;
                    done += b.size;
                    continue;
                }
                other => other?,
            }
            if let Files::Check(c) = files {
                c.state.add_tested(&b.hash, c.now)?;
            }
        }
        store.add_blob(&b.hash, b.size).map_err(local)?;
        done += b.size;
        progress(done, total);
    }
    let (mut set, mut refused) = (None, Vec::new());
    for d in &manifest.docs {
        files.go_on()?;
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
    let downloaded = pieces.downloaded;
    drop(pieces);
    std::fs::remove_file(&spool).map_err(|e| io(&spool, e))?;
    Ok(Restored { manifest, store, downloaded, erased, refused })
}

/// Where a test restores to.
pub struct Scratch<'a> {
    pub dir: &'a Path,
    /// [`Files::Keep`] leaves what was restored there, blobs and all; otherwise it's
    /// deleted once compared.
    pub files: Files<'a>,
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
    let Scratch { dir, mut files } = scratch;
    let keep = matches!(files, Files::Keep);
    let _ = remove(dir);
    let result = (|| {
        let name = newest(client, device)?
            .ok_or_else(|| Error::Local("there's no backup of this device on the server yet".into()))?;
        let restored = match restore(vault, client, &name, dir, &mut files, progress) {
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
            blobs: m.blobs.len() as u64 - restored.erased,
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
    if let (Ok((report, _)), Files::Check(c)) = (&result, files)
        && report.problem_count == 0
    {
        c.state.forget_tested()?;
    }
    result
}

fn remove(dir: &Path) -> Result<()> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(io(dir, e)),
        _ => Ok(()),
    }
}

/// The backup's pieces, read from the server. The last pack is held in memory. Pieces
/// wanted after the blobs (the documents') are used in any order and together may not
/// fit there, so they're put aside in a file as their pack goes by.
struct Pieces<'a> {
    vault: &'a VaultKey,
    client: &'a Client,
    packs: &'a [String],
    last: Option<(u32, Vec<u8>)>,
    /// The pieces to put aside, by pack: offset and length.
    later: HashMap<u32, Vec<(u64, u64)>>,
    spool: File,
    path: PathBuf,
    /// Where in `spool` the piece at an offset in a pack is.
    aside: HashMap<(u32, u64), u64>,
    downloaded: u64,
}

impl<'a> Pieces<'a> {
    fn new<'p>(
        vault: &'a VaultKey,
        client: &'a Client,
        packs: &'a [String],
        wanted_later: impl Iterator<Item = &'p Piece>,
        path: &Path,
        downloaded: u64,
    ) -> Result<Pieces<'a>> {
        let mut later: HashMap<u32, Vec<(u64, u64)>> = HashMap::new();
        for p in wanted_later {
            if let At::Packed { pack, offset } = p.at {
                later.entry(pack).or_default().push((offset, p.len));
            }
        }
        let spool = File::options().read(true).write(true).create_new(true).open(path);
        Ok(Pieces {
            vault,
            client,
            packs,
            last: None,
            later,
            spool: spool.map_err(|e| io(path, e))?,
            path: path.into(),
            aside: HashMap::new(),
            downloaded,
        })
    }

    /// A piece's bytes, checked against its name.
    fn get(&mut self, piece: &Piece) -> Result<Vec<u8>> {
        let bytes = match &piece.at {
            At::Alone { object } => {
                fetch(self.vault, self.client, "objects", ObjectKind::Blob, object, &mut self.downloaded)?
            }
            At::Packed { pack, offset } => self.packed(*pack, *offset, piece.len)?,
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

    /// Whether `blob` can't come back because the server let go of some of it, as the
    /// user erased it: its object was deleted, or its place in a pack blanked.
    fn erased(&mut self, blob: &BlobEntry) -> Result<bool> {
        for piece in &blob.pieces {
            let object = match &piece.at {
                At::Alone { object } => object,
                At::Packed { pack, .. } => match self.packs.get(*pack as usize) {
                    Some(name) => name,
                    None => return Ok(false),
                },
            };
            let gone = match (self.client.removed(object)?, &piece.at) {
                (None, _) | (Some(true), At::Alone { .. }) => false,
                (Some(false), _) => true,
                (Some(true), At::Packed { pack, offset }) => {
                    let bytes = self.packed(*pack, *offset, piece.len)?;
                    !bytes.is_empty() && bytes.iter().all(|b| *b == 0)
                }
            };
            if gone {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn packed(&mut self, pack: u32, offset: u64, len: u64) -> Result<Vec<u8>> {
        if let Some(&at) = self.aside.get(&(pack, offset)) {
            let mut bytes = Vec::new();
            self.spool
                .seek(SeekFrom::Start(at))
                .and_then(|_| (&self.spool).take(len).read_to_end(&mut bytes))
                .map_err(|e| io(&self.path, e))?;
            return Ok(bytes);
        }
        if self.last.as_ref().is_none_or(|(held, _)| *held != pack) {
            let plain = self.download(pack)?;
            self.last = Some((pack, plain));
        }
        let (_, plain) = self.last.as_ref().expect("just put there");
        Ok(cut(plain, offset, len).to_vec())
    }

    /// Download a pack, putting aside what's wanted from it later.
    fn download(&mut self, pack: u32) -> Result<Vec<u8>> {
        let name = self
            .packs
            .get(pack as usize)
            .ok_or_else(|| damaged("", format!("the backup names pack {pack}, which it doesn't list")))?;
        let plain = fetch(self.vault, self.client, "objects", ObjectKind::Pack, name, &mut self.downloaded)?;
        let said = |e| io(&self.path, e);
        for (offset, len) in self.later.remove(&pack).unwrap_or_default() {
            let at = self.spool.seek(SeekFrom::End(0)).map_err(said)?;
            self.spool.write_all(cut(&plain, offset, len)).map_err(said)?;
            self.aside.insert((pack, offset), at);
        }
        Ok(plain)
    }
}

/// `len` bytes of `pack` from `offset`: none if they aren't all there, which the check
/// against the piece's hash then finds.
fn cut(pack: &[u8], offset: u64, len: u64) -> &[u8] {
    let end = offset.checked_add(len).and_then(|end| usize::try_from(end).ok());
    end.and_then(|end| pack.get(offset as usize..end)).unwrap_or_default()
}

/// Bring one blob back from its pieces, a piece at a time, and check it: into `files`, or
/// nowhere.
fn bring_back(files: Option<&db::Blobs>, pieces: &mut Pieces, blob: &BlobEntry) -> Result<()> {
    let next = blob.pieces.iter().map(|p| pieces.get(p));
    let mut from = Parts { next, now: Default::default(), error: None };
    let came = match files {
        Some(files) => files.write(&mut from, blob.size).map_err(|e| e.to_string()),
        None => hash_of(&mut from).map_err(|e| e.to_string()),
    };
    if let Some(e) = from.error {
        return Err(e);
    }
    let (hash, size) = came.map_err(|e| Error::Local(format!("blob {}: {e}", blob.hash)))?;
    if hash != blob.hash || size != blob.size {
        return Err(damaged("", format!("blob {} came back as something else", blob.hash)));
    }
    Ok(())
}

/// The SHA-256 and size of what `from` holds.
fn hash_of(from: &mut impl Read) -> std::io::Result<(String, u64)> {
    let (mut hasher, mut size) = (Sha256::default(), 0);
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = from.read(&mut buf)?;
        if n == 0 {
            return Ok((hasher.hex(), size));
        }
        hasher.update(&buf[..n]);
        size += n as u64;
    }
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
    open(vault, object, name, &sealed)
}

/// Decrypt the object or manifest `name`.
pub(super) fn open(vault: &VaultKey, object: ObjectKind, name: &str, sealed: &[u8]) -> Result<Vec<u8>> {
    let mut plain = Vec::with_capacity(sealed.len());
    decrypt(vault, object, name, sealed, &mut plain)
        .map_err(|e| damaged(name, format!("{name} didn't decrypt: {e}")))?;
    Ok(plain)
}

fn damaged(object: &str, why: String) -> Error {
    Error::Damaged { object: object.to_owned(), why }
}

fn io(path: &Path, e: std::io::Error) -> Error {
    Error::Local(format!("{}: {e}", path.display()))
}
