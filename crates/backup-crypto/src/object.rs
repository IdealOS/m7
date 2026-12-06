//! Encrypted objects: what a device uploads, and how it names them.
//!
//! ```text
//! header (26 bytes): "IDBK" | version 1 | kind | log2(chunk size) | nonce prefix (19 random bytes)
//! then chunks:       ciphertext (chunk size, the last one shorter) | tag (16)
//! ```
//!
//! Each chunk is sealed with XChaCha20-Poly1305 under the kind's key, with the nonce
//! `prefix | chunk number (4 bytes, big-endian) | 1 if it's the last chunk, else 0` and
//! the header and the object's name as associated data (the STREAM construction). So
//! a chunk can't be dropped, moved or cut off, and an object can't be passed off under
//! another name, without decryption failing. Chunks are 1 MiB, so memory stays small
//! however big the object: encrypt and decrypt stream from a reader to a writer.
//!
//! Decryption writes each chunk once it checks out, before the next is read. A failure
//! part-way means the whole object is bad: write to a temporary file, and keep it only
//! when [`decrypt`] returns Ok.
//!
//! Names are the HMAC-SHA256, under the vault's name key, of the kind and the
//! plaintext's SHA-256 ([`object_name`]): the same blob gets the same name from any of
//! the vault's devices, so it's uploaded once, while the server can't tell whether a
//! device holds a file it knows.

use crate::keys::VaultKey;
use chacha20poly1305::aead::{AeadInOut, KeyInit};
use chacha20poly1305::{Tag, XChaCha20Poly1305, XNonce};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::io::{self, Read, Write};

const MAGIC: &[u8; 4] = b"IDBK";
pub const HEADER_LEN: usize = 26;
const TAG_LEN: usize = 16;
/// 1 MiB chunks.
pub const CHUNK_LOG2: u8 = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ObjectKind {
    /// A pack of snapshot pages (and small blobs).
    Pack = 1,
    /// A blob stored alone.
    Blob = 2,
    /// A snapshot's manifest.
    Manifest = 3,
}

impl ObjectKind {
    fn from_byte(b: u8) -> Option<ObjectKind> {
        match b {
            1 => Some(ObjectKind::Pack),
            2 => Some(ObjectKind::Blob),
            3 => Some(ObjectKind::Manifest),
            _ => None,
        }
    }

    fn key_label(self) -> &'static [u8] {
        match self {
            ObjectKind::Pack => b"pack key",
            ObjectKind::Blob => b"blob key",
            ObjectKind::Manifest => b"manifest key",
        }
    }
}

/// An object's name on the server: 64 hex digits.
pub fn object_name(vault: &VaultKey, kind: ObjectKind, plaintext_sha256: &[u8; 32]) -> String {
    let key = vault.derive(b"name key");
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&key[..]).expect("any key length");
    mac.update(&[kind as u8]);
    mac.update(plaintext_sha256);
    hex::encode(mac.finalize().into_bytes())
}

/// The size of an object encrypted from `plain_len` bytes: what to send as
/// Content-Length before encrypting it as it streams up.
pub fn encrypted_len(plain_len: u64) -> u64 {
    let chunk = 1u64 << CHUNK_LOG2;
    let chunks = plain_len.div_ceil(chunk).max(1);
    HEADER_LEN as u64 + plain_len + chunks * TAG_LEN as u64
}

/// Why an object couldn't be decrypted.
#[derive(Debug)]
pub enum DecryptError {
    Io(io::Error),
    /// Not an object of this format and kind.
    Format(&'static str),
    /// Changed, cut short, under another name, or not this vault's: nothing in it can be trusted.
    Authentication,
}

impl From<io::Error> for DecryptError {
    fn from(e: io::Error) -> Self {
        DecryptError::Io(e)
    }
}

impl std::fmt::Display for DecryptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DecryptError::Io(e) => write!(f, "{e}"),
            DecryptError::Format(why) => write!(f, "not a backup object: {why}"),
            DecryptError::Authentication => write!(f, "the object was changed or isn't this vault's"),
        }
    }
}

impl std::error::Error for DecryptError {}

/// Encrypt everything `plain` holds into `out` as object `name`; returns the bytes
/// written, which [`encrypted_len`] predicts.
pub fn encrypt(
    vault: &VaultKey,
    kind: ObjectKind,
    name: &str,
    mut plain: impl Read,
    mut out: impl Write,
) -> io::Result<u64> {
    let mut header = [0u8; HEADER_LEN];
    header[..4].copy_from_slice(MAGIC);
    header[4] = 1;
    header[5] = kind as u8;
    header[6] = CHUNK_LOG2;
    getrandom::fill(&mut header[7..]).expect("the system's random source");
    out.write_all(&header)?;
    let cipher = cipher(vault, kind);
    let aad = associated_data(&header, name);
    let chunk = 1usize << CHUNK_LOG2;
    let mut buf = vec![0u8; chunk];
    let mut carried: Option<u8> = None;
    let mut written = HEADER_LEN as u64;
    for counter in 0u32.. {
        let mut n = 0;
        if let Some(byte) = carried.take() {
            buf[0] = byte;
            n = 1;
        }
        n += fill(&mut plain, &mut buf[n..])?;
        // A full chunk is the last only if nothing follows it: look one byte ahead.
        let last = n < chunk || {
            let mut next = [0u8];
            let more = fill(&mut plain, &mut next)? == 1;
            carried = more.then_some(next[0]);
            !more
        };
        let tag = cipher
            .encrypt_inout_detached(&nonce(&header, counter, last), &aad, (&mut buf[..n]).into())
            .map_err(|_| io::Error::other("encryption failed"))?;
        out.write_all(&buf[..n])?;
        out.write_all(&tag)?;
        written += (n + TAG_LEN) as u64;
        if last {
            return Ok(written);
        }
    }
    Err(io::Error::other("an object of over 4 billion chunks"))
}

/// Decrypt object `name` of `kind` from `sealed` into `out`; returns the plaintext's
/// length. See the module's note on failures part-way.
pub fn decrypt(
    vault: &VaultKey,
    kind: ObjectKind,
    name: &str,
    mut sealed: impl Read,
    mut out: impl Write,
) -> Result<u64, DecryptError> {
    let mut header = [0u8; HEADER_LEN];
    if fill(&mut sealed, &mut header)? < HEADER_LEN || &header[..4] != MAGIC {
        return Err(DecryptError::Format("no header"));
    }
    if header[4] != 1 {
        return Err(DecryptError::Format("a newer version"));
    }
    if ObjectKind::from_byte(header[5]) != Some(kind) {
        return Err(DecryptError::Format("another kind of object"));
    }
    if !(12..=24).contains(&header[6]) {
        return Err(DecryptError::Format("chunk size"));
    }
    let cipher = cipher(vault, kind);
    let aad = associated_data(&header, name);
    let sealed_chunk = (1usize << header[6]) + TAG_LEN;
    let mut buf = vec![0u8; sealed_chunk];
    let mut carried: Option<u8> = None;
    let mut plain_len = 0u64;
    for counter in 0u32.. {
        let mut n = 0;
        if let Some(byte) = carried.take() {
            buf[0] = byte;
            n = 1;
        }
        n += fill(&mut sealed, &mut buf[n..])?;
        if n < TAG_LEN {
            return Err(DecryptError::Authentication); // cut short
        }
        let last = n < sealed_chunk || {
            let mut next = [0u8];
            let more = fill(&mut sealed, &mut next)? == 1;
            carried = more.then_some(next[0]);
            !more
        };
        let (data, tag) = buf[..n].split_at_mut(n - TAG_LEN);
        let tag = Tag::try_from(&*tag).expect("16 bytes");
        cipher
            .decrypt_inout_detached(&nonce(&header, counter, last), &aad, data.into(), &tag)
            .map_err(|_| DecryptError::Authentication)?;
        out.write_all(data)?;
        plain_len += data.len() as u64;
        if last {
            return Ok(plain_len);
        }
    }
    Err(DecryptError::Format("over 4 billion chunks"))
}

fn cipher(vault: &VaultKey, kind: ObjectKind) -> XChaCha20Poly1305 {
    XChaCha20Poly1305::new_from_slice(&vault.derive(kind.key_label())[..]).expect("a 32-byte key")
}

fn associated_data(header: &[u8; HEADER_LEN], name: &str) -> Vec<u8> {
    let mut aad = header.to_vec();
    aad.extend_from_slice(name.as_bytes());
    aad
}

fn nonce(header: &[u8; HEADER_LEN], counter: u32, last: bool) -> XNonce {
    let mut nonce = [0u8; 24];
    nonce[..19].copy_from_slice(&header[7..]);
    nonce[19..23].copy_from_slice(&counter.to_be_bytes());
    nonce[23] = u8::from(last);
    XNonce::from(nonce)
}

/// Read until `buf` is full or the reader ends; how much was read.
fn fill(reader: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match reader.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sealed(vault: &VaultKey, name: &str, plain: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let n = encrypt(vault, ObjectKind::Blob, name, plain, &mut out).unwrap();
        assert_eq!(
            (n, out.len() as u64),
            (encrypted_len(plain.len() as u64), encrypted_len(plain.len() as u64))
        );
        out
    }

    fn opened(
        vault: &VaultKey,
        kind: ObjectKind,
        name: &str,
        sealed: &[u8],
    ) -> Result<Vec<u8>, DecryptError> {
        let mut out = Vec::new();
        decrypt(vault, kind, name, sealed, &mut out).map(|_| out)
    }

    #[test]
    fn every_size_round_trips() {
        let vault = VaultKey::generate();
        let chunk = 1usize << CHUNK_LOG2;
        for len in [0, 1, 1000, chunk - 1, chunk, chunk + 1, 3 * chunk, 3 * chunk + 17] {
            let plain: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            let sealed = sealed(&vault, "n", &plain);
            assert!(opened(&vault, ObjectKind::Blob, "n", &sealed).unwrap() == plain, "{len} bytes");
        }
    }

    #[test]
    fn the_same_bytes_encrypt_differently_each_time() {
        let vault = VaultKey::generate();
        assert_ne!(sealed(&vault, "n", b"same"), sealed(&vault, "n", b"same"));
    }

    #[test]
    fn tampering_of_any_kind_fails() {
        let vault = VaultKey::generate();
        let chunk = 1usize << CHUNK_LOG2;
        let plain = vec![5u8; 2 * chunk + 100];
        let good = sealed(&vault, "n", &plain);
        let auth = |bytes: &[u8], kind, name| {
            matches!(opened(&vault, kind, name, bytes), Err(DecryptError::Authentication))
        };

        let mut flipped = good.clone();
        flipped[HEADER_LEN + 10] ^= 1;
        assert!(auth(&flipped, ObjectKind::Blob, "n"), "a flipped bit");
        let mut header = good.clone();
        header[10] ^= 1; // the nonce prefix
        assert!(auth(&header, ObjectKind::Blob, "n"), "a changed header");
        assert!(auth(&good, ObjectKind::Blob, "other name"), "another name");
        assert!(auth(&good[..good.len() - 1], ObjectKind::Blob, "n"), "cut by a byte");
        // Cut exactly after a whole chunk: that chunk wasn't sealed as the last.
        assert!(auth(&good[..HEADER_LEN + chunk + TAG_LEN], ObjectKind::Blob, "n"), "cut at a chunk");
        let mut extended = good.clone();
        extended.extend_from_slice(&good[HEADER_LEN..HEADER_LEN + 50]);
        assert!(auth(&extended, ObjectKind::Blob, "n"), "bytes added");
        // Chunks swapped.
        let one = HEADER_LEN..HEADER_LEN + chunk + TAG_LEN;
        let two = one.end..one.end + chunk + TAG_LEN;
        let mut swapped = good[..HEADER_LEN].to_vec();
        swapped.extend_from_slice(&good[two]);
        swapped.extend_from_slice(&good[one]);
        swapped.extend_from_slice(&good[HEADER_LEN + 2 * (chunk + TAG_LEN)..]);
        assert!(auth(&swapped, ObjectKind::Blob, "n"), "chunks swapped");
        // Another vault's key.
        assert!(matches!(
            opened(&VaultKey::generate(), ObjectKind::Blob, "n", &good),
            Err(DecryptError::Authentication)
        ));
        // Another kind is refused from the header.
        assert!(matches!(opened(&vault, ObjectKind::Pack, "n", &good), Err(DecryptError::Format(_))));
        assert!(matches!(opened(&vault, ObjectKind::Blob, "n", b"nonsense"), Err(DecryptError::Format(_))));
    }

    #[test]
    fn names_are_stable_per_vault_and_kind() {
        let vault = VaultKey::from_bytes([3; 32]);
        let hash = [7u8; 32];
        let name = object_name(&vault, ObjectKind::Blob, &hash);
        assert_eq!(name.len(), 64);
        assert_eq!(name, object_name(&VaultKey::from_bytes([3; 32]), ObjectKind::Blob, &hash));
        assert_ne!(name, object_name(&vault, ObjectKind::Pack, &hash));
        assert_ne!(name, object_name(&VaultKey::from_bytes([4; 32]), ObjectKind::Blob, &hash));
        assert_ne!(name, hex::encode(hash));
    }
}
