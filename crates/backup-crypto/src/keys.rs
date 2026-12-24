//! The key hierarchy.
//!
//! ```text
//! recovery code (12 words, 128 bits)
//!   ├─ HKDF ──────────────► signing key (Ed25519): the device's credential on the server
//!   ├─ HKDF ──────────────► key file name ("keyfile-…"), a manifest on the server
//!   ├─ HKDF ──────────────► reset key (X25519): opens the password vault's key (`reset.rs`)
//!   └─ Argon2id (salt and settings in the key file) ─► wrapping key
//!                                                        └─ unwraps ─► vault key (random, 32 bytes)
//!                                                                        ├─ HKDF ─► pack key
//!                                                                        ├─ HKDF ─► blob key
//!                                                                        ├─ HKDF ─► manifest key
//!                                                                        ├─ HKDF ─► name key (HMAC object names)
//!                                                                        └─ HKDF ─► computers key (connections between the vault's computers)
//! ```
//!
//! The **vault key** encrypts everything and never changes, so a new recovery code
//! ([`KeyFile::seal`] with the same vault key) re-wraps it without re-uploading data.
//! The device keeps the vault key in secretsd for daily use; the recovery code is only
//! needed again to restore onto a new card or to change the code.
//!
//! The signing key comes from the code through plain HKDF, not Argon2: a fresh card
//! must sign in before it can fetch the key file holding Argon2's salt and settings.
//! That's sound because the code carries 128 random bits, too many to guess however
//! fast each guess is; Argon2 is there for the wrapped vault key, on top.

use crate::recovery::RecoveryCode;
use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{AeadInOut, KeyInit};
use chacha20poly1305::{Tag, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::Zeroizing;

const HKDF_SALT: &[u8] = b"idealos-backup-v1";

/// 32 bytes from `secret` for one purpose (`label`), with HKDF-SHA256.
pub(crate) fn hkdf32(secret: &[u8], label: &[u8]) -> Zeroizing<[u8; 32]> {
    let mut out = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(Some(HKDF_SALT), secret)
        .expand(label, &mut out[..])
        .expect("32 bytes is a valid length");
    out
}

/// The key everything in a vault is encrypted under. Its `Debug` doesn't show it.
#[derive(Clone)]
pub struct VaultKey(Zeroizing<[u8; 32]>);

impl std::fmt::Debug for VaultKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("VaultKey(..)")
    }
}

impl VaultKey {
    pub fn generate() -> VaultKey {
        let mut key = Zeroizing::new([0u8; 32]);
        getrandom::fill(&mut key[..]).expect("the system's random source");
        VaultKey(key)
    }

    /// For keeping it in secretsd, and reading it back.
    pub fn from_bytes(bytes: [u8; 32]) -> VaultKey {
        VaultKey(Zeroizing::new(bytes))
    }

    pub fn to_bytes(&self) -> Zeroizing<[u8; 32]> {
        self.0.clone()
    }

    /// The key this vault's computers share, to know each other by when they connect
    /// directly (`crates/computer-link`).
    pub fn computers_key(&self) -> Zeroizing<[u8; 32]> {
        self.derive(b"computers key")
    }

    pub(crate) fn derive(&self, label: &[u8]) -> Zeroizing<[u8; 32]> {
        hkdf32(&self.0[..], label)
    }
}

/// Argon2id's settings for a key file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdfParams {
    pub memory_kib: u32,
    pub iterations: u32,
    pub parallelism: u32,
}

impl KdfParams {
    /// About a second on a Pi 4, as #145 asks: 0.72–1.06 s measured
    /// (`docs/backup-encryption.md`). 64 MiB is comfortable on a 2 GB Pi.
    pub const DEFAULT: KdfParams = KdfParams { memory_kib: 64 * 1024, iterations: 3, parallelism: 1 };

    /// The most a key file may ask for. A key file comes from the server, so this keeps
    /// a tampered one from making the device allocate gigabytes or spin for minutes.
    pub const MAX: KdfParams = KdfParams { memory_kib: 1024 * 1024, iterations: 16, parallelism: 4 };

    fn within_limits(&self) -> bool {
        (8..=Self::MAX.memory_kib).contains(&self.memory_kib)
            && (1..=Self::MAX.iterations).contains(&self.iterations)
            && (1..=Self::MAX.parallelism).contains(&self.parallelism)
    }
}

/// The key file: the vault key, wrapped under a key derived from the recovery code.
/// Stored on the server as the manifest [`RecoveryCode::key_file_name`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyFile {
    pub format: String,
    pub version: u32,
    pub kdf: KeyFileKdf,
    /// Nonce (24 bytes), then the vault key encrypted (32) and its tag (16), hex.
    pub vault_key: String,
    pub created: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyFileKdf {
    pub algorithm: String,
    #[serde(flatten)]
    pub params: KdfParams,
    /// 16 random bytes, hex.
    pub salt: String,
}

const FORMAT: &str = "idealos-backup-keyfile";
const KEY_FILE_AAD: &[u8] = b"idealos-backup keyfile v1";

/// Why a key file can't be opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyFileError {
    /// Not a key file, or one of a version this build doesn't know.
    Format(String),
    /// Argon2 settings past [`KdfParams::MAX`].
    Limits,
    /// The recovery code isn't the one this key file was made with (or it was changed).
    WrongCode,
}

impl std::fmt::Display for KeyFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KeyFileError::Format(why) => write!(f, "not a key file this build can read: {why}"),
            KeyFileError::Limits => write!(f, "the key file asks for more memory or time than allowed"),
            KeyFileError::WrongCode => write!(f, "that recovery code doesn't open this backup's key file"),
        }
    }
}

impl std::error::Error for KeyFileError {}

impl KeyFile {
    /// Wrap `vault` under `code`. With the vault key of an existing backup and a new
    /// code, this is changing the recovery code: nothing else is re-encrypted.
    pub fn seal(vault: &VaultKey, code: &RecoveryCode, params: KdfParams, now: u64) -> KeyFile {
        let mut salt = [0u8; 16];
        getrandom::fill(&mut salt).expect("the system's random source");
        let mut nonce = [0u8; 24];
        getrandom::fill(&mut nonce).expect("the system's random source");
        let wrapping = wrapping_key(code, &salt, params).expect("our own parameters are valid");
        let cipher = XChaCha20Poly1305::new_from_slice(&wrapping[..]).expect("a 32-byte key");
        let mut sealed = vault.to_bytes();
        let tag = cipher
            .encrypt_inout_detached(&XNonce::from(nonce), KEY_FILE_AAD, (&mut sealed[..]).into())
            .expect("32 bytes encrypt");
        let mut wrapped = Vec::with_capacity(72);
        wrapped.extend_from_slice(&nonce);
        wrapped.extend_from_slice(&sealed[..]);
        wrapped.extend_from_slice(&tag);
        KeyFile {
            format: FORMAT.into(),
            version: 1,
            kdf: KeyFileKdf { algorithm: "argon2id".into(), params, salt: hex::encode(salt) },
            vault_key: hex::encode(wrapped),
            created: now,
        }
    }

    /// The vault key, given the recovery code. Takes Argon2's time (about a second).
    pub fn open(&self, code: &RecoveryCode) -> Result<VaultKey, KeyFileError> {
        if self.format != FORMAT || self.version != 1 || self.kdf.algorithm != "argon2id" {
            return Err(KeyFileError::Format(format!("{} version {}", self.format, self.version)));
        }
        if !self.kdf.params.within_limits() {
            return Err(KeyFileError::Limits);
        }
        let mut salt = [0u8; 16];
        hex::decode_to_slice(&self.kdf.salt, &mut salt).map_err(|_| KeyFileError::Format("salt".into()))?;
        let mut wrapped = [0u8; 72];
        hex::decode_to_slice(&self.vault_key, &mut wrapped)
            .map_err(|_| KeyFileError::Format("wrapped key".into()))?;
        let wrapping = wrapping_key(code, &salt, self.kdf.params).map_err(KeyFileError::Format)?;
        let cipher = XChaCha20Poly1305::new_from_slice(&wrapping[..]).expect("a 32-byte key");
        let nonce = XNonce::try_from(&wrapped[..24]).expect("24 bytes");
        let tag = Tag::try_from(&wrapped[56..]).expect("16 bytes");
        let mut key = Zeroizing::new([0u8; 32]);
        key.copy_from_slice(&wrapped[24..56]);
        cipher
            .decrypt_inout_detached(&nonce, KEY_FILE_AAD, (&mut key[..]).into(), &tag)
            .map_err(|_| KeyFileError::WrongCode)?;
        Ok(VaultKey(key))
    }

    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec_pretty(self).expect("a key file serializes")
    }

    pub fn from_json(bytes: &[u8]) -> Result<KeyFile, KeyFileError> {
        serde_json::from_slice(bytes).map_err(|e| KeyFileError::Format(e.to_string()))
    }
}

fn wrapping_key(
    code: &RecoveryCode,
    salt: &[u8; 16],
    params: KdfParams,
) -> Result<Zeroizing<[u8; 32]>, String> {
    let params = Params::new(params.memory_kib, params.iterations, params.parallelism, Some(32))
        .map_err(|e| e.to_string())?;
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(&code.secret()[..], salt, &mut key[..])
        .map_err(|e| e.to_string())?;
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Quick settings for tests; the real ones take a second.
    const FAST: KdfParams = KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 };

    #[test]
    fn the_right_code_opens_the_key_file_and_no_other() {
        let code = RecoveryCode::generate();
        let vault = VaultKey::generate();
        let file = KeyFile::from_json(&KeyFile::seal(&vault, &code, FAST, 1).to_json()).unwrap();
        assert_eq!(file.open(&code).unwrap().to_bytes(), vault.to_bytes());
        assert_eq!(file.open(&RecoveryCode::generate()).unwrap_err(), KeyFileError::WrongCode);
    }

    #[test]
    fn a_new_code_rewraps_the_same_vault_key() {
        let (old, new) = (RecoveryCode::generate(), RecoveryCode::generate());
        let vault = VaultKey::generate();
        let first = KeyFile::seal(&vault, &old, FAST, 1);
        let rewrapped = KeyFile::seal(&first.open(&old).unwrap(), &new, FAST, 2);
        assert_eq!(rewrapped.open(&new).unwrap().to_bytes(), vault.to_bytes());
        assert_ne!(rewrapped.kdf.salt, first.kdf.salt);
        assert_ne!(old.key_file_name(), new.key_file_name());
    }

    #[test]
    fn tampered_key_files_are_refused() {
        let code = RecoveryCode::generate();
        let file = KeyFile::seal(&VaultKey::generate(), &code, FAST, 1);

        let mut greedy = file.clone();
        greedy.kdf.params.memory_kib = 8 * 1024 * 1024; // 8 GiB
        assert_eq!(greedy.open(&code).unwrap_err(), KeyFileError::Limits);

        let mut flipped = file.clone();
        let mut bytes = hex::decode(&flipped.vault_key).unwrap();
        bytes[30] ^= 1;
        flipped.vault_key = hex::encode(bytes);
        assert_eq!(flipped.open(&code).unwrap_err(), KeyFileError::WrongCode);

        let mut other_salt = file.clone();
        other_salt.kdf.salt = hex::encode([9u8; 16]);
        assert_eq!(other_salt.open(&code).unwrap_err(), KeyFileError::WrongCode);

        let mut future = file;
        future.version = 2;
        assert!(matches!(future.open(&code), Err(KeyFileError::Format(_))));
        assert!(matches!(KeyFile::from_json(b"{}"), Err(KeyFileError::Format(_))));
    }

    #[test]
    fn each_purpose_gets_its_own_key() {
        let vault = VaultKey::from_bytes([1; 32]);
        assert_ne!(vault.derive(b"pack key")[..], vault.derive(b"blob key")[..]);
        assert_eq!(vault.derive(b"pack key")[..], VaultKey::from_bytes([1; 32]).derive(b"pack key")[..]);
        assert!(!format!("{vault:?}").contains('1'));
    }
}
