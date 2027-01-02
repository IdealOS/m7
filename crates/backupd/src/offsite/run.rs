//! One offsite backup, start to finish ([`back_up`]), and checking the record of what's
//! uploaded against the server ([`verify`]).
//!
//! 1. **Read** the database in one short read transaction: every kept document's
//!    pieces and the blobs they refer to. Pieces not yet uploaded are copied to a spool
//!    file beside the record, so the transaction ends before any network work.
//! 2. **Upload** the new pieces: documents' and small blobs' in packs, big blobs in
//!    parts, recording each object's pieces once it's stored.
//! 3. **Manifest:** say where every piece of this backup is, and upload that last.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use backup_crypto::{ObjectKind, VaultKey, encrypt, object_name};
use protocol::backup::OffsiteBackedUp;
use protocol::sha256::Sha256;

use super::client::{Client, Put};
use super::format::{
    ALONE, At, BlobEntry, DocEntry, FORMAT, Manifest, PACK_TARGET, PART, PackBuilder, Piece, VERSION,
    manifest_name,
};
use super::state::{Located, State};
use super::{Error, Result};

/// Where a backup's documents and blobs come from: dbd's database file and blob
/// directory, and the password vault, sealed ([`passwordsd::backup::read`]).
pub struct Source<'a> {
    pub db: &'a Path,
    pub blobs: &'a Path,
    pub passwords: Option<&'a [u8]>,
}

/// What a backup sends: the vault key, the server, and the types to leave out.
pub struct Target<'a> {
    pub vault: &'a VaultKey,
    pub client: &'a Client,
    pub left_out: &'a [String],
}

/// Bytes done so far and the total, as a backup goes.
pub type Progress<'a> = &'a mut dyn FnMut(u64, u64);

/// A piece to upload: where its bytes are now.
enum Pending {
    /// At `offset` in the spool.
    Spooled { sha256: String, offset: u64, len: u64 },
    /// A small blob, all of it.
    Blob { hash: String, len: u64 },
}

/// Back `source` up to `target`, taken at `taken` (ms since the epoch), using and
/// updating `state`'s record of what's uploaded. `spool` is a scratch file.
pub fn back_up(
    source: &Source,
    target: &Target,
    state: &mut State,
    spool: &Path,
    taken: i64,
    progress: Progress,
) -> Result<OffsiteBackedUp> {
    let local = |e: db::Error| Error::Local(format!("reading the database: {e}"));
    state.forget_gone()?;

    // 1. Read.
    let mut spooled = Spool::create(spool)?;
    let mut docs: Vec<(DocEntry, Vec<(String, u64)>)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut pending: Vec<Pending> = Vec::new();
    let mut reader = db::export::Reader::open(source.db).map_err(local)?;
    let (peer, change_set, left, blobs) = reader
        .read(|r| {
            let left = r.for_each_doc(target.left_out, |d| {
                let mut pieces = Vec::with_capacity(1 + d.changes.len());
                for bytes in std::iter::once(&d.snapshot).chain(&d.changes) {
                    let sha = protocol::sha256::hex(bytes);
                    if seen.insert(sha.clone()) && state.piece(&sha).map_err(as_db)?.is_none() {
                        let offset = spooled.add(bytes).map_err(as_db)?;
                        pending.push(Pending::Spooled {
                            sha256: sha.clone(),
                            offset,
                            len: bytes.len() as u64,
                        });
                    }
                    pieces.push((sha, bytes.len() as u64));
                }
                let entry = DocEntry {
                    id: d.id,
                    doc_type: d.doc_type,
                    created: d.created,
                    updated: d.updated,
                    creator: d.creator,
                    pieces: Vec::new(),
                };
                docs.push((entry, pieces));
                Ok(())
            })?;
            Ok((r.peer()?, r.newest_change_set()?.map_or(0, |c| c.0), left, r.blobs(target.left_out)?))
        })
        .map_err(local)?;
    let passwords = source.passwords.map(|bytes| (protocol::sha256::hex(bytes), bytes));
    if let Some((sha, bytes)) = &passwords
        && seen.insert(sha.clone())
        && state.piece(sha)?.is_none()
    {
        let offset = spooled.add(bytes)?;
        pending.push(Pending::Spooled { sha256: sha.clone(), offset, len: bytes.len() as u64 });
    }
    let spooled = spooled.finish()?;
    let device = crate::set::device_name(peer);

    // 2. Upload: first what goes in packs, then big blobs.
    let mut big = Vec::new();
    for (hash, size) in &blobs {
        if *size <= ALONE {
            if seen.insert(hash.clone()) && state.piece(hash)?.is_none() {
                pending.push(Pending::Blob { hash: hash.clone(), len: *size });
            }
        } else if state.big_blob(hash)?.is_none() {
            big.push((hash.clone(), *size));
        }
    }
    let total = pending.iter().map(|p| match p {
        Pending::Spooled { len, .. } | Pending::Blob { len, .. } => *len,
    });
    let total = total.sum::<u64>() + big.iter().map(|(_, n)| n).sum::<u64>();
    // The vault's room, so a full vault is said plainly, not as a connection the
    // server cut off mid-upload.
    let vault = target.client.vault()?;
    let room = vault.quota.saturating_sub(vault.used);
    let mut sent = Sent::new(total, room);
    progress(0, total);

    let mut pack = PackBuilder::default();
    for p in pending {
        let (sha, bytes) = match p {
            Pending::Spooled { sha256, offset, len } => (sha256, spooled.read(offset, len)?),
            Pending::Blob { hash, len } => {
                let bytes = read_blob(source.blobs, &hash, len)?;
                (hash, bytes)
            }
        };
        pack.add(&sha, &bytes);
        sent.done += bytes.len() as u64;
        if pack.len() >= PACK_TARGET {
            upload_pack(target, state, &mut pack, &mut sent)?;
            progress(sent.done, total);
        }
    }
    if !pack.is_empty() {
        upload_pack(target, state, &mut pack, &mut sent)?;
    }
    progress(sent.done, total);
    for (hash, size) in big {
        upload_big_blob(source.blobs, target, state, &hash, size, &mut sent, progress)?;
    }
    drop(spooled);
    let _ = std::fs::remove_file(spool);

    // 3. Manifest.
    let mut packs: Vec<String> = Vec::new();
    let mut pack_numbers: HashMap<String, u32> = HashMap::new();
    let mut locate = |sha: &str, len: u64| -> Result<Piece> {
        let at = state.piece(sha)?.ok_or_else(|| Error::Local(format!("piece {sha} wasn't uploaded")))?;
        let at = if at.packed {
            let next = packs.len() as u32;
            let pack = *pack_numbers.entry(at.object.clone()).or_insert_with(|| {
                packs.push(at.object.clone());
                next
            });
            At::Packed { pack, offset: at.offset }
        } else {
            At::Alone { object: at.object }
        };
        Ok(Piece { sha256: sha.to_owned(), len, at })
    };
    let mut entries = Vec::with_capacity(docs.len());
    let mut bytes_total = 0;
    for (mut entry, pieces) in docs {
        for (sha, len) in pieces {
            bytes_total += len;
            entry.pieces.push(locate(&sha, len)?);
        }
        entries.push(entry);
    }
    let mut blob_entries = Vec::with_capacity(blobs.len());
    for (hash, size) in &blobs {
        bytes_total += size;
        let pieces = if *size <= ALONE {
            vec![locate(hash, *size)?]
        } else {
            let parts =
                state.big_blob(hash)?.ok_or_else(|| Error::Local(format!("blob {hash} wasn't uploaded")))?;
            let mut pieces = Vec::with_capacity(parts.len());
            let mut left = *size;
            for sha in parts {
                let len = left.min(PART as u64);
                left -= len;
                pieces.push(locate(&sha, len)?);
            }
            pieces
        };
        blob_entries.push(BlobEntry { hash: hash.clone(), size: *size, pieces });
    }
    let passwords = match passwords {
        Some((sha, bytes)) => {
            bytes_total += bytes.len() as u64;
            Some(locate(&sha, bytes.len() as u64)?)
        }
        None => None,
    };
    let manifest = Manifest {
        format: FORMAT.into(),
        version: VERSION,
        device: device.clone(),
        taken,
        change_set,
        left_out: target.left_out.to_vec(),
        packs,
        docs: entries,
        blobs: blob_entries,
        passwords,
    };
    let name = manifest_name(&device, taken);
    let plain = serde_json::to_vec(&manifest).expect("a manifest serializes");
    let sealed = seal(target.vault, ObjectKind::Manifest, &name, &plain)?;
    sent.put(target.client, "manifests", &name, &sealed)?;
    check_sample(target, state, &name, &plain, &manifest)?;

    Ok(OffsiteBackedUp {
        name,
        taken,
        docs: manifest.docs.len() as u64,
        blobs: manifest.blobs.len() as u64,
        left_out_docs: left.docs,
        left_out_bytes: left.bytes,
        pieces_uploaded: sent.pieces,
        objects_uploaded: sent.objects,
        bytes_uploaded: sent.bytes,
        bytes_total,
    })
}

/// Objects read back after a backup.
const SAMPLE: usize = 4;

/// Read the manifest back from the server, and some of the objects it names. One that
/// doesn't come back as it went is forgotten, to go up again with the next backup.
fn check_sample(
    target: &Target,
    state: &mut State,
    name: &str,
    plain: &[u8],
    manifest: &Manifest,
) -> Result<()> {
    let mut downloaded = 0;
    let mut get = |kind: &str, object: ObjectKind, name: &str| {
        super::restore::fetch(target.vault, target.client, kind, object, name, &mut downloaded)
    };
    if get("manifests", ObjectKind::Manifest, name)? != plain {
        return Err(Error::Damaged {
            object: name.to_owned(),
            why: "the list of what's in the backup came back different".into(),
        });
    }
    let alone = manifest.blobs.iter().flat_map(|b| &b.pieces).filter_map(|p| match &p.at {
        At::Alone { object } => Some((ObjectKind::Blob, object)),
        At::Packed { .. } => None,
    });
    let objects: Vec<_> = manifest.packs.iter().map(|p| (ObjectKind::Pack, p)).chain(alone).collect();
    let count = objects.len().min(SAMPLE);
    for i in 0..count {
        let (kind, object) = objects[(manifest.taken as usize + i * objects.len() / count) % objects.len()];
        // Decrypting checks every byte, and that it's the object it should be.
        match get("objects", kind, object) {
            Err(Error::Damaged { object, why }) => {
                state.add_damaged(&object)?;
                let why = format!("reading some of the backup back failed: {why}");
                return Err(Error::Damaged { object, why });
            }
            got => got.map(|_| ())?,
        }
    }
    Ok(())
}

/// Forget pieces whose object the server no longer holds. Returns how many.
pub fn verify(client: &Client, state: &mut State) -> Result<u64> {
    let objects: HashSet<String> = client.list("objects")?.into_iter().map(|o| o.name).collect();
    state.keep_only(&objects)
}

/// What's been sent so far.
pub(super) struct Sent {
    /// Plaintext bytes handled, of `total`, for progress.
    done: u64,
    total: u64,
    objects: u64,
    pieces: u64,
    /// Encrypted bytes uploaded.
    bytes: u64,
    /// Bytes the vault had room for at the start, less what's gone up since.
    room: u64,
}

impl Sent {
    pub(super) fn new(total: u64, room: u64) -> Sent {
        Sent { done: 0, total, objects: 0, pieces: 0, bytes: 0, room }
    }

    /// Upload an object, if the vault has room for it.
    fn put(&mut self, client: &Client, kind: &str, name: &str, sealed: &[u8]) -> Result<Put> {
        let len = sealed.len() as u64;
        if len > self.room {
            return Err(Error::Full(format!(
                "the backup vault is full: {} MB more won't fit in its {} MB left",
                len.div_ceil(1 << 20),
                self.room >> 20
            )));
        }
        let put = client.put(kind, name, sealed)?;
        if put == Put::Stored {
            self.room -= len;
            if kind == "objects" {
                self.objects += 1;
            }
            self.bytes += len;
        }
        Ok(put)
    }
}

/// The name for an object whose plaintext has `digest`: the same for the same bytes, so
/// they go up once. But the server keeps what it has under a name, so if that's damaged
/// its replacement needs another.
fn name_for(vault: &VaultKey, state: &State, kind: ObjectKind, mut digest: [u8; 32]) -> Result<String> {
    loop {
        let name = object_name(vault, kind, &digest);
        if !state.is_damaged(&name)? {
            return Ok(name);
        }
        let mut next = Sha256::default();
        next.update(&digest);
        digest = next.digest();
    }
}

pub(super) fn upload_pack(
    target: &Target,
    state: &mut State,
    pack: &mut PackBuilder,
    sent: &mut Sent,
) -> Result<()> {
    let (plain, items) = pack.finish();
    let mut hasher = Sha256::default();
    hasher.update(&plain);
    let name = name_for(target.vault, state, ObjectKind::Pack, hasher.digest())?;
    let sealed = seal(target.vault, ObjectKind::Pack, &name, &plain)?;
    sent.put(target.client, "objects", &name, &sealed)?;
    sent.pieces += items.len() as u64;
    let located: Vec<(String, Located)> = items
        .into_iter()
        .map(|i| (i.sha256, Located { object: name.clone(), offset: i.offset, len: i.len, packed: true }))
        .collect();
    state.add_pieces(&located)
}

/// Upload a big blob in [`PART`]s, skipping parts already uploaded, and check it's
/// still the blob its name says.
pub(super) fn upload_big_blob(
    blobs: &Path,
    target: &Target,
    state: &mut State,
    hash: &str,
    size: u64,
    sent: &mut Sent,
    progress: Progress,
) -> Result<()> {
    let path = crate::set::blob_path(blobs, hash);
    let mut file = File::open(&path).map_err(|e| Error::Local(format!("blob {hash}: {e}")))?;
    let mut whole = Sha256::default();
    let mut parts = Vec::new();
    let mut buf = vec![0u8; PART];
    let mut read_total = 0u64;
    loop {
        let n = fill(&mut file, &mut buf).map_err(|e| Error::Local(format!("blob {hash}: {e}")))?;
        if n == 0 {
            break;
        }
        let part = &buf[..n];
        whole.update(part);
        read_total += n as u64;
        let sha = protocol::sha256::hex(part);
        if state.piece(&sha)?.is_none() {
            let mut hasher = Sha256::default();
            hasher.update(part);
            let name = name_for(target.vault, state, ObjectKind::Blob, hasher.digest())?;
            let sealed = seal(target.vault, ObjectKind::Blob, &name, part)?;
            sent.put(target.client, "objects", &name, &sealed)?;
            sent.pieces += 1;
            state.add_pieces(&[(
                sha.clone(),
                Located { object: name, offset: 0, len: n as u64, packed: false },
            )])?;
        }
        parts.push(sha);
        sent.done += n as u64;
        progress(sent.done, sent.total);
    }
    if read_total != size || whole.hex() != hash {
        return Err(Error::Local(format!("blob {hash} is damaged: its contents don't match its name")));
    }
    state.set_big_blob(hash, &parts)
}

/// A small blob's bytes, checked against its name.
pub(super) fn read_blob(blobs: &Path, hash: &str, len: u64) -> Result<Vec<u8>> {
    let path = crate::set::blob_path(blobs, hash);
    let bytes = std::fs::read(&path).map_err(|e| Error::Local(format!("blob {hash}: {e}")))?;
    if bytes.len() as u64 != len || protocol::sha256::hex(&bytes) != hash {
        return Err(Error::Local(format!("blob {hash} is damaged: its contents don't match its name")));
    }
    Ok(bytes)
}

pub(super) fn seal(vault: &VaultKey, kind: ObjectKind, name: &str, plain: &[u8]) -> Result<Vec<u8>> {
    let mut sealed = Vec::with_capacity(backup_crypto::encrypted_len(plain.len() as u64) as usize);
    encrypt(vault, kind, name, plain, &mut sealed).map_err(|e| Error::Local(format!("encrypting: {e}")))?;
    Ok(sealed)
}

fn fill(r: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..])? {
            0 => break,
            got => n += got,
        }
    }
    Ok(n)
}

fn as_db(e: Error) -> db::Error {
    db::Error::Io(e.to_string())
}

/// New pieces, copied out of the database while it's read.
struct Spool {
    path: PathBuf,
    out: BufWriter<File>,
    len: u64,
}

impl Spool {
    fn create(path: &Path) -> Result<Spool> {
        // Read back once written: open for both.
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)
            .map_err(|e| Error::Local(format!("{}: {e}", path.display())))?;
        Ok(Spool { path: path.to_owned(), out: BufWriter::with_capacity(1 << 20, file), len: 0 })
    }

    fn add(&mut self, bytes: &[u8]) -> Result<u64> {
        let offset = self.len;
        self.out.write_all(bytes).map_err(|e| Error::Local(format!("{}: {e}", self.path.display())))?;
        self.len += bytes.len() as u64;
        Ok(offset)
    }

    fn finish(self) -> Result<Spooled> {
        let mut file =
            self.out.into_inner().map_err(|e| Error::Local(format!("the spool: {}", e.error())))?;
        file.flush().map_err(|e| Error::Local(format!("the spool: {e}")))?;
        Ok(Spooled { file })
    }
}

struct Spooled {
    file: File,
}

impl Spooled {
    fn read(&self, offset: u64, len: u64) -> Result<Vec<u8>> {
        let mut file = &self.file;
        let mut bytes = vec![0u8; len as usize];
        file.seek(SeekFrom::Start(offset))
            .and_then(|_| file.read_exact(&mut bytes))
            .map_err(|e| Error::Local(format!("the spool: {e}")))?;
        Ok(bytes)
    }
}
