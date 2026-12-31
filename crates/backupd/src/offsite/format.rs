//! What an offsite backup is on the server: packs, blobs and a manifest, each
//! encrypted on the device ([`backup_crypto::object`]).
//!
//! A backup is made of **pieces**, each named by the SHA-256 of its bytes:
//!
//! - each document's Loro snapshot, and each Loro update logged since it
//!   ([`db::export::DocParts`]): an edit adds one small piece, not a new copy of the
//!   document;
//! - each blob of up to [`ALONE`] bytes;
//! - each [`PART`]-sized part of a bigger blob.
//!
//! Small pieces go up together in **packs** of about [`PACK_TARGET`] bytes, as
//! restic does, so a day's few hundred edits are a request or two, not hundreds. A pack
//! is its pieces one after another, then an index of them (JSON) and the index's length
//! (8 bytes, little-endian), so a pack can be read without the manifest. Big blobs'
//! parts go up alone. Packs and parts are objects named by
//! [`backup_crypto::object_name`], so the same bytes from any of the vault's devices go
//! up once.
//!
//! The **manifest** says what one backup holds: every document (its id, type, times
//! and pieces) and blob (its hash, size and pieces), the sealed password vault (one
//! piece), and where each piece is. It's
//! uploaded last, as manifest `snapshot-<device>-<taken ms>`, so a backup cut short
//! leaves pieces that the next one reuses but no manifest that names missing ones.

use serde::{Deserialize, Serialize};

/// The manifest's format, and its version.
pub const FORMAT: &str = "idealos-offsite-backup";
pub const VERSION: u32 = 1;
/// A pack is closed and uploaded once it holds this many bytes of pieces.
pub const PACK_TARGET: usize = 8 << 20;
/// Blobs bigger than this go up alone, in parts, rather than in a pack.
pub const ALONE: u64 = 1 << 20;
/// The size of a big blob's parts (the last is shorter).
pub const PART: usize = 16 << 20;

/// What one backup holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: String,
    pub version: u32,
    /// The device backed up: its database's peer id, in hex.
    pub device: String,
    /// When it was taken (ms since the epoch), and the newest change set then.
    pub taken: i64,
    pub change_set: i64,
    /// The document types left out (mail).
    pub left_out: Vec<String>,
    /// The packs pieces are in; [`At::Packed`] counts from 0 in this list.
    pub packs: Vec<String>,
    pub docs: Vec<DocEntry>,
    pub blobs: Vec<BlobEntry>,
    /// The password vault, sealed under its own passphrase ([`passwordsd::backup`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passwords: Option<Piece>,
}

/// One document: import its pieces, in order, into a `LoroDoc`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocEntry {
    pub id: String,
    #[serde(rename = "type")]
    pub doc_type: String,
    pub created: i64,
    pub updated: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator: Option<String>,
    pub pieces: Vec<Piece>,
}

/// One blob: its pieces, one after another, are its bytes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlobEntry {
    /// Its SHA-256, as dbd names it.
    pub hash: String,
    pub size: u64,
    pub pieces: Vec<Piece>,
}

/// A piece of plaintext, and where it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Piece {
    pub sha256: String,
    pub len: u64,
    #[serde(flatten)]
    pub at: At,
}

impl Piece {
    /// The pack it's in, if it's in one.
    pub fn pack(&self) -> Option<u32> {
        match self.at {
            At::Packed { pack, .. } => Some(pack),
            At::Alone { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum At {
    /// At `offset` in pack number `pack` (of [`Manifest::packs`]).
    Packed { pack: u32, offset: u64 },
    /// All of object `object`.
    Alone { object: String },
}

/// One piece in a pack, as the pack's own index lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackItem {
    pub sha256: String,
    pub offset: u64,
    pub len: u64,
}

#[derive(Serialize, Deserialize)]
struct PackIndex {
    items: Vec<PackItem>,
}

/// A pack being filled.
#[derive(Default)]
pub struct PackBuilder {
    bytes: Vec<u8>,
    items: Vec<PackItem>,
}

impl PackBuilder {
    /// Add a piece; returns its offset.
    pub fn add(&mut self, sha256: &str, piece: &[u8]) -> u64 {
        let offset = self.bytes.len() as u64;
        self.bytes.extend_from_slice(piece);
        self.items.push(PackItem { sha256: sha256.into(), offset, len: piece.len() as u64 });
        offset
    }

    /// Bytes of pieces so far.
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The pack's plaintext, index included, and what it holds; the builder is empty
    /// again.
    pub fn finish(&mut self) -> (Vec<u8>, Vec<PackItem>) {
        let items = std::mem::take(&mut self.items);
        let mut bytes = std::mem::take(&mut self.bytes);
        let index = serde_json::to_vec(&PackIndex { items: items.clone() }).expect("an index serializes");
        bytes.extend_from_slice(&index);
        bytes.extend_from_slice(&(index.len() as u64).to_le_bytes());
        (bytes, items)
    }
}

/// A pack's index, read from its plaintext.
pub fn pack_index(pack: &[u8]) -> Result<Vec<PackItem>, String> {
    let bad = || "not a pack".to_string();
    let (rest, len) = pack.split_last_chunk::<8>().ok_or_else(bad)?;
    let len = usize::try_from(u64::from_le_bytes(*len)).map_err(|_| bad())?;
    let start = rest.len().checked_sub(len).ok_or_else(bad)?;
    let PackIndex { items } =
        serde_json::from_slice(&rest[start..]).map_err(|e| format!("a pack's index: {e}"))?;
    if items.iter().any(|i| i.offset.checked_add(i.len).is_none_or(|end| end > start as u64)) {
        return Err("a pack's index points past its pieces".into());
    }
    Ok(items)
}

/// The manifest name of a backup of `device` taken at `taken`.
pub fn manifest_name(device: &str, taken: i64) -> String {
    format!("snapshot-{device}-{taken}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pack_lists_its_own_pieces() {
        let mut pack = PackBuilder::default();
        assert_eq!(pack.add("a", b"hello"), 0);
        assert_eq!(pack.add("b", b"world!"), 5);
        assert_eq!(pack.len(), 11);
        let (bytes, items) = pack.finish();
        assert_eq!((pack.is_empty(), pack.len()), (true, 0));
        assert_eq!(pack_index(&bytes).unwrap(), items);
        let b = &items[1];
        assert_eq!(&bytes[b.offset as usize..(b.offset + b.len) as usize], b"world!");
        assert!(pack_index(b"short").is_err());
        let mut lying = bytes.clone();
        let n = lying.len();
        lying[n - 8..].copy_from_slice(&(n as u64).to_le_bytes());
        assert!(pack_index(&lying).is_err());
    }

    #[test]
    fn pieces_say_where_they_are_in_few_bytes() {
        let packed = Piece { sha256: "ab".into(), len: 3, at: At::Packed { pack: 2, offset: 9 } };
        let alone = Piece { sha256: "cd".into(), len: 4, at: At::Alone { object: "ef".into() } };
        let json = serde_json::to_string(&[&packed, &alone]).unwrap();
        assert_eq!(
            json,
            r#"[{"sha256":"ab","len":3,"pack":2,"offset":9},{"sha256":"cd","len":4,"object":"ef"}]"#
        );
        let back: Vec<Piece> = serde_json::from_str(&json).unwrap();
        assert_eq!(back, [packed, alone]);
    }
}
