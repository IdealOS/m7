//! Sealing sync records (`docs/sync-protocol.md`, epic moxonhq/moxon-os#142, #150).
//!
//! Sync sends each document's changes to the server as records in that document's
//! log. The server sees only the log's name, a keyed hash of the document id, and
//! sealed bytes:
//!
//! ```text
//! log name: HMAC-SHA256(vault's sync name key, document id), 64 hex digits
//! record:   nonce (24 random bytes) | XChaCha20-Poly1305(sync key, nonce, AAD, payload)
//! AAD:      "idealos-sync-v1" | log name
//! payload:  header length (4 bytes, big-endian) | header JSON | Loro bytes
//! header:   {"id": document id, "type": its type, "created": ms,
//!            "updated": ms, or missing from older devices}
//! ```
//!
//! The log name in the AAD means a record can't be moved to another document's
//! log. The server may replay a record or drop one; replaying is harmless (Loro
//! ignores changes it has), and a dropped one leaves the document behind until
//! the device that made it sends again. Both keys come from the vault key, so
//! every device in the vault, a browser included, can read every record.

use chacha20poly1305::aead::{AeadInOut, KeyInit};
use chacha20poly1305::{Tag, XChaCha20Poly1305, XNonce};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::VaultKey;

const AAD_PREFIX: &[u8] = b"idealos-sync-v1";
const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;

/// The most bytes of a record's header.
const MAX_HEADER: usize = 4096;

/// A document's changes, as they travel inside a sealed record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Payload {
    pub id: String,
    pub doc_type: String,
    /// When the document was made (ms).
    pub created: i64,
    /// When it was last changed (ms). Devices didn't always send it.
    pub updated: Option<i64>,
    /// Loro updates, or a snapshot.
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError {
    /// Too short, or not sealed by this vault for this log.
    Sealed,
    /// It opened, but what's inside isn't a payload.
    Payload(String),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::Sealed => f.write_str("not a record sealed by this vault for this log"),
            OpenError::Payload(why) => write!(f, "not a sync payload: {why}"),
        }
    }
}

impl std::error::Error for OpenError {}

/// A vault's keys for sync. Its `Debug` doesn't show them.
#[derive(Clone)]
pub struct SyncKeys {
    seal: Zeroizing<[u8; 32]>,
    name: Zeroizing<[u8; 32]>,
}

impl std::fmt::Debug for SyncKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SyncKeys(..)")
    }
}

impl SyncKeys {
    pub fn new(vault: &VaultKey) -> SyncKeys {
        SyncKeys { seal: vault.derive(b"sync key"), name: vault.derive(b"sync name key") }
    }

    /// The name of document `id`'s log.
    pub fn log_name(&self, id: &str) -> String {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&self.name[..]).expect("any key length");
        mac.update(id.as_bytes());
        hex::encode(mac.finalize().into_bytes())
    }

    /// Seal `payload` for its document's log. Returns the log's name and the record.
    pub fn seal(&self, payload: &Payload) -> (String, Vec<u8>) {
        let log = self.log_name(&payload.id);
        let mut header =
            serde_json::json!({"id": payload.id, "type": payload.doc_type, "created": payload.created});
        if let Some(updated) = payload.updated {
            header["updated"] = updated.into();
        }
        let header = header.to_string();
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce).expect("the system's random source");
        let mut record = Vec::with_capacity(NONCE_LEN + 4 + header.len() + payload.bytes.len() + TAG_LEN);
        record.extend_from_slice(&nonce);
        record.extend_from_slice(&(header.len() as u32).to_be_bytes());
        record.extend_from_slice(header.as_bytes());
        record.extend_from_slice(&payload.bytes);
        let tag = XChaCha20Poly1305::new(&(*self.seal).into())
            .encrypt_inout_detached(&XNonce::from(nonce), &aad(&log), (&mut record[NONCE_LEN..]).into())
            .expect("a record fits XChaCha20-Poly1305's limits");
        record.extend_from_slice(&tag);
        (log, record)
    }

    /// Open a record from log `log`.
    pub fn open(&self, log: &str, record: &[u8]) -> Result<Payload, OpenError> {
        if record.len() < NONCE_LEN + TAG_LEN {
            return Err(OpenError::Sealed);
        }
        let (nonce, rest) = record.split_at(NONCE_LEN);
        let (sealed, tag) = rest.split_at(rest.len() - TAG_LEN);
        let nonce: [u8; NONCE_LEN] = nonce.try_into().expect("split at its length");
        let tag = Tag::try_from(tag).expect("split at its length");
        let mut plain = sealed.to_vec();
        XChaCha20Poly1305::new(&(*self.seal).into())
            .decrypt_inout_detached(&XNonce::from(nonce), &aad(log), plain.as_mut_slice().into(), &tag)
            .map_err(|_| OpenError::Sealed)?;
        let bad = |why: &str| OpenError::Payload(why.to_string());
        if plain.len() < 4 {
            return Err(bad("no header"));
        }
        let header_len = u32::from_be_bytes(plain[..4].try_into().expect("4 bytes")) as usize;
        if header_len > MAX_HEADER || plain.len() < 4 + header_len {
            return Err(bad("header length"));
        }
        let header: serde_json::Value = serde_json::from_slice(&plain[4..4 + header_len])
            .map_err(|e| OpenError::Payload(e.to_string()))?;
        let id = header["id"].as_str().ok_or_else(|| bad("no id"))?.to_string();
        let doc_type = header["type"].as_str().ok_or_else(|| bad("no type"))?.to_string();
        let created = header["created"].as_i64().ok_or_else(|| bad("no created"))?;
        let updated = header["updated"].as_i64();
        // A record that names another document than its log's was moved or forged.
        if self.log_name(&id) != log {
            return Err(bad("its id isn't its log's"));
        }
        Ok(Payload { id, doc_type, created, updated, bytes: plain[4 + header_len..].to_vec() })
    }
}

/// One sync record as the server keeps and returns it (`GET /v1/sync/changes`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Its place in the vault's records, from 1.
    pub seq: u64,
    /// Its log's name, 64 hex digits.
    pub log: String,
    pub record: Vec<u8>,
}

/// Entries as a response body: for each, its sequence number (8 bytes, BE), its
/// log name (32), the record's length (4, BE) and the record.
pub fn encode(entries: &[Entry]) -> Vec<u8> {
    let mut out = Vec::with_capacity(entries.iter().map(|e| 44 + e.record.len()).sum());
    for e in entries {
        out.extend_from_slice(&e.seq.to_be_bytes());
        out.extend_from_slice(&hex::decode(&e.log).expect("stored names are hex"));
        out.extend_from_slice(&(e.record.len() as u32).to_be_bytes());
        out.extend_from_slice(&e.record);
    }
    out
}

/// The entries in a response body [`encode`] made.
pub fn decode(mut body: &[u8]) -> Option<Vec<Entry>> {
    let mut out = Vec::new();
    while !body.is_empty() {
        if body.len() < 44 {
            return None;
        }
        let seq = u64::from_be_bytes(body[..8].try_into().ok()?);
        let log = hex::encode(&body[8..40]);
        let len = u32::from_be_bytes(body[40..44].try_into().ok()?) as usize;
        let record = body.get(44..44 + len)?.to_vec();
        out.push(Entry { seq, log, record });
        body = &body[44 + len..];
    }
    Some(out)
}

fn aad(log: &str) -> Vec<u8> {
    [AAD_PREFIX, log.as_bytes()].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload() -> Payload {
        Payload {
            id: "0193b2c4-0000-7000-8000-000000000001".into(),
            doc_type: "Todo".into(),
            created: 5,
            updated: Some(7),
            bytes: vec![1, 2, 3],
        }
    }

    #[test]
    fn a_record_opens_with_the_vaults_keys_and_only_in_its_log() {
        let keys = SyncKeys::new(&VaultKey::from_bytes([3; 32]));
        let (log, record) = keys.seal(&payload());
        assert_eq!(log.len(), 64);
        assert_eq!(keys.open(&log, &record).unwrap(), payload());
        // A record from before they had the time of the last change.
        let old = Payload { updated: None, ..payload() };
        assert_eq!(keys.open(&log, &keys.seal(&old).1).unwrap(), old);
        // Same names on every device of the vault; a fresh nonce each time.
        let again = SyncKeys::new(&VaultKey::from_bytes([3; 32]));
        assert_eq!(again.log_name(&payload().id), log);
        assert_ne!(again.seal(&payload()).1, record);

        let other_log = keys.log_name("someone else");
        assert_eq!(keys.open(&other_log, &record), Err(OpenError::Sealed));
        let other_vault = SyncKeys::new(&VaultKey::from_bytes([4; 32]));
        assert_eq!(other_vault.open(&log, &record), Err(OpenError::Sealed));
        let mut flipped = record.clone();
        flipped[30] ^= 1;
        assert_eq!(keys.open(&log, &flipped), Err(OpenError::Sealed));
        assert_eq!(keys.open(&log, &record[..10]), Err(OpenError::Sealed));
    }
}
