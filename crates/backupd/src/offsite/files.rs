//! The files of synced documents (#151): photos, PDFs, songs and their thumbnails.
//!
//! Sync carries a document without the blobs it refers to. Offsite backup already has
//! them on the server, sealed under the same vault key, but only a backup's manifest
//! says which object holds which. So a device also tells the vault where they are:
//!
//! 1. **Share** ([`share`]): each blob a synced document refers to, and no device has
//!    told of, is uploaded as a backup would (and counted as backed up), smallest first
//!    so thumbnails come before what they're of. Then where they are goes in the
//!    vault's sync records, sealed like a document's, under the type [`TYPE`]. Devices
//!    that don't know the type pass it over.
//! 2. **Learn:** [`super::sync::sync_once`] hands those records back
//!    ([`super::sync::Synced::files`]), and [`State::add_files`] keeps them.
//! 3. **Fetch** ([`fetch`]) downloads one into a blob directory. A small one comes in a
//!    pack with others, which are kept too: a screenful of thumbnails is a few requests.

use std::io::Read;

use backup_crypto::sync::{Payload, SyncKeys};
use backup_crypto::{ObjectKind, VaultKey};
use protocol::sha256;
use serde::{Deserialize, Serialize};

use super::client::Client;
use super::format::{ALONE, PACK_TARGET, PackBuilder, pack_index};
use super::removing::Gone;
use super::run::{Sent, Source, Target, read_blob, upload_big_blob, upload_pack};
use super::state::{Located, State};
use super::{Error, Result};

/// The type of the records saying where files are, and the id of the log they're all
/// in. Not a document type, so it can't be mistaken for one.
pub const TYPE: &str = "$files";
/// Files told of in one record: about 300 KB.
const PER_RECORD: usize = 1000;

/// A blob, and where the server has it: its parts, one after another, are its bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shared {
    pub hash: String,
    pub size: u64,
    pub parts: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    pub sha256: String,
    #[serde(flatten)]
    pub at: Located,
}

/// What the vault's devices told of its files, in the order they did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Told {
    /// Where these are.
    Files(Vec<Shared>),
    /// The server is to let go of these ([`super::removing`]).
    Erased(Vec<Gone>),
}

/// Tell the vault where the files of `source`'s synced documents are, uploading what
/// the server doesn't have. Returns how many files that was.
pub fn share(source: &Source, vault: &VaultKey, client: &Client, state: &mut State) -> Result<usize> {
    state.forget_gone()?;
    let blobs = db::export::Reader::open(source.db)
        .and_then(|mut r| r.read(|r| r.synced_blobs()))
        .map_err(|e| Error::Local(format!("reading the database: {e}")))?;
    let mut new = Vec::new();
    for (hash, size) in blobs {
        if state.file(&hash)?.is_none() {
            new.push((hash, size));
        }
    }
    if new.is_empty() {
        return Ok(0);
    }
    let room = client.vault()?;
    let target = Target { vault, client, left_out: &[] };
    let mut sent = Sent::new(0, room.quota.saturating_sub(room.used));
    let mut told = Teller { keys: SyncKeys::new(vault), client, files: Vec::new(), told: 0 };

    let mut pack = PackBuilder::default();
    let mut packing: Vec<(String, u64)> = Vec::new();
    for (hash, size) in new {
        // A file that's damaged or gone here holds up only itself.
        if size > ALONE {
            if state.big_blob(&hash)?.is_none() {
                match upload_big_blob(source.blobs, &target, state, &hash, size, &mut sent, &mut |_, _| {}) {
                    Err(Error::Local(why)) => {
                        log::warn!("sharing files: {why}");
                        continue;
                    }
                    other => other?,
                }
            }
            told.add(state, hash, size)?;
        } else if state.piece(&hash)?.is_some() {
            told.add(state, hash, size)?;
        } else {
            match read_blob(source.blobs, &hash, size) {
                Ok(bytes) => pack.add(&hash, &bytes),
                Err(why) => {
                    log::warn!("sharing files: {why}");
                    continue;
                }
            };
            packing.push((hash, size));
            if pack.len() >= PACK_TARGET {
                upload_pack(&target, state, &mut pack, &mut sent)?;
                for (hash, size) in packing.drain(..) {
                    told.add(state, hash, size)?;
                }
            }
        }
    }
    if !pack.is_empty() {
        upload_pack(&target, state, &mut pack, &mut sent)?;
        for (hash, size) in packing {
            told.add(state, hash, size)?;
        }
    }
    told.flush(state)?;
    Ok(told.told)
}

/// Files on the server that the vault's devices haven't heard of yet.
struct Teller<'a> {
    keys: SyncKeys,
    client: &'a Client,
    files: Vec<Shared>,
    told: usize,
}

impl Teller<'_> {
    fn add(&mut self, state: &mut State, hash: String, size: u64) -> Result<()> {
        let pieces =
            if size > ALONE { state.big_blob(&hash)?.unwrap_or_default() } else { vec![hash.clone()] };
        let mut parts = Vec::with_capacity(pieces.len());
        for sha256 in pieces {
            let at = state
                .piece(&sha256)?
                .ok_or_else(|| Error::Local(format!("part {sha256} of blob {hash} wasn't uploaded")))?;
            parts.push(Part { sha256, at });
        }
        self.files.push(Shared { hash, size, parts });
        if self.files.len() >= PER_RECORD { self.flush(state) } else { Ok(()) }
    }

    fn flush(&mut self, state: &mut State) -> Result<()> {
        if self.files.is_empty() {
            return Ok(());
        }
        let bytes = serde_json::to_vec(&self.files).expect("files serialize");
        let payload = Payload { id: TYPE.into(), doc_type: TYPE.into(), created: 0, updated: None, bytes };
        let (log, record) = self.keys.seal(&payload);
        self.client.sync_append(&log, &record)?;
        state.add_files(&self.files)?;
        self.told += self.files.len();
        self.files.clear();
        Ok(())
    }
}

/// The files a record of type [`TYPE`] tells of.
pub(super) fn read(record: &[u8]) -> std::result::Result<Vec<Shared>, String> {
    let files: Vec<Shared> = serde_json::from_slice(record).map_err(|e| e.to_string())?;
    if files.iter().any(|f| !db::valid_blob_hash(&f.hash)) {
        return Err("a file whose name isn't a hash".into());
    }
    Ok(files)
}

/// Download blob `hash` into `files`, and whatever else shares its pack. Every byte is
/// checked against the hash. False if no device has told where it is.
pub fn fetch(
    vault: &VaultKey,
    client: &Client,
    state: &State,
    files: &db::Blobs,
    hash: &str,
) -> Result<bool> {
    fetch_telling(vault, client, state, files, hash, &mut |_, _| {})
}

/// [`fetch`], calling `progress` with the bytes there so far and in all, after each part.
pub fn fetch_telling(
    vault: &VaultKey,
    client: &Client,
    state: &State,
    files: &db::Blobs,
    hash: &str,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<bool> {
    let Some(file) = state.file(hash)? else { return Ok(false) };
    let get = |kind, at: &Located| super::restore::fetch(vault, client, "objects", kind, &at.object, &mut 0);
    if let [part] = &file.parts[..]
        && part.at.packed
    {
        let pack = get(ObjectKind::Pack, &part.at)?;
        let damaged = |why: String| Error::Damaged { object: part.at.object.clone(), why };
        let mut found = false;
        for item in pack_index(&pack).map_err(damaged)? {
            // A pack holds documents' pieces too: only what's known to be a file is kept.
            let wanted = item.sha256 == hash;
            if !wanted && state.file(&item.sha256)?.is_none() {
                continue;
            }
            let bytes = &pack[item.offset as usize..(item.offset + item.len) as usize];
            if sha256::hex(bytes) == item.sha256 {
                write(files, &item.sha256, item.len, &mut &bytes[..])?;
                found |= wanted;
            }
        }
        return if found { Ok(true) } else { Err(damaged(format!("blob {hash} isn't in its pack"))) };
    }
    let mut there = 0;
    let next = file.parts.iter().map(|p| {
        let part = get(ObjectKind::Blob, &p.at)?;
        there += part.len() as u64;
        progress(there, file.size);
        Ok(part)
    });
    let mut from = Parts { next, now: Default::default(), error: None };
    let written = write(files, hash, file.size, &mut from);
    match from.error {
        Some(e) => Err(e),
        None => written.map(|()| true),
    }
}

fn write(files: &db::Blobs, hash: &str, size: u64, from: &mut impl Read) -> Result<()> {
    let local = |e: db::Error| Error::Local(format!("blob {hash}: {e}"));
    let (got, _) = files.write(from, size).map_err(local)?;
    if got != hash {
        files.remove(&got).map_err(local)?;
        return Err(Error::Damaged {
            object: String::new(),
            why: format!("blob {hash} came back as something else"),
        });
    }
    Ok(())
}

/// Parts read as one stream, each downloaded as it's reached.
pub(super) struct Parts<I> {
    pub next: I,
    pub now: std::io::Cursor<Vec<u8>>,
    /// Why reading failed, if it did.
    pub error: Option<Error>,
}

impl<I: Iterator<Item = Result<Vec<u8>>>> Read for Parts<I> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let n = self.now.read(buf)?;
            if n > 0 || buf.is_empty() {
                return Ok(n);
            }
            match self.next.next() {
                None => return Ok(0),
                Some(Ok(bytes)) => self.now = std::io::Cursor::new(bytes),
                Some(Err(e)) => {
                    let said = std::io::Error::other(e.to_string());
                    self.error = Some(e);
                    return Err(said);
                }
            }
        }
    }
}
