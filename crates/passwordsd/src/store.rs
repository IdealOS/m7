//! The vault: one SQLite file of sealed logins, and the vault key wrapped under
//! the passphrase.
//!
//! ```text
//! passphrase ─ Argon2id (salt and settings stored beside it) ─► wrapping key
//!                                                                └─ unwraps ─► vault key (random, 32 bytes)
//!                                                                                └─ seals each login
//! ```
//!
//! Each login is its whole [`SavedLogin`] as JSON, sealed with XChaCha20-Poly1305 under
//! the vault key, with a fresh random nonce per write and its id as associated
//! data, so a sealed login moved to another row won't open. Nothing about a login
//! is stored in the clear, not even its site: `list` and `matches` open them all,
//! which takes well under a millisecond each.
//!
//! The vault key never changes, so a new passphrase only re-wraps it. Each way of
//! opening the vault is a row in `keys`: `passphrase`, and `recovery`, the vault key sealed
//! to the backup recovery code's reset key ([`backup_crypto::reset`]), which can set a
//! new passphrase. backupd gives that key's public half ([`Vault::set_reset_key`]), and
//! the row is made when the vault is next opened; nothing on the device can open it. The vault key is held only while unlocked, and dropped (and
//! zeroed) on lock.

use std::path::Path;

use argon2::{Algorithm, Argon2, Params, Version};
use backup_crypto::reset::Sealed;
use backup_crypto::{RecoveryCode, ResetKey};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use protocol::passwords::{
    LoginSummary, MAX_ENTRIES, MAX_FIELD_BYTES, MAX_NOTES_BYTES, MAX_ORIGINS, MAX_PASSPHRASE_BYTES,
    MIN_PASSPHRASE_CHARS, SavedLogin, SavedLoginsResult,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::site::related;

#[derive(Debug)]
pub enum Error {
    /// The request is bad: a field too long, a passphrase too short.
    Invalid(String),
    NotSetUp,
    AlreadySetUp,
    Locked,
    WrongPassphrase,
    /// A recovery code that isn't one, or isn't the one the vault can be reset with.
    WrongCode(String),
    /// No recovery code can reset this vault.
    NoCode,
    NotFound,
    /// The file, the database, or a sealed login that won't open.
    Internal(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::Invalid(why) | Error::Internal(why) | Error::WrongCode(why) => f.write_str(why),
            Error::NoCode => f.write_str("no recovery code can reset this vault's passphrase"),
            Error::NotSetUp => f.write_str("the password vault isn't set up yet"),
            Error::AlreadySetUp => f.write_str("the password vault is already set up"),
            Error::Locked => f.write_str("the password vault is locked"),
            Error::WrongPassphrase => f.write_str("that passphrase doesn't open the password vault"),
            Error::NotFound => f.write_str("no such login"),
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Error {
        Error::Internal(format!("database: {e}"))
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Argon2id's settings, stored with each wrapped key so they can change later.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kdf {
    pub memory_kib: u32,
    pub iterations: u32,
    pub parallelism: u32,
}

impl Kdf {
    /// What backup-crypto uses for its key file: about a second on the Pi 4.
    pub const DEFAULT: Kdf = Kdf { memory_kib: 64 * 1024, iterations: 3, parallelism: 1 };
    /// The most a stored row may ask for, so a damaged one can't take all memory.
    const MAX: Kdf = Kdf { memory_kib: 1024 * 1024, iterations: 16, parallelism: 4 };
    /// Cheap settings, for tests only.
    pub const TEST: Kdf = Kdf { memory_kib: 8, iterations: 1, parallelism: 1 };

    fn ok(&self) -> bool {
        (8..=Self::MAX.memory_kib).contains(&self.memory_kib)
            && (1..=Self::MAX.iterations).contains(&self.iterations)
            && (1..=Self::MAX.parallelism).contains(&self.parallelism)
    }

    fn derive(&self, passphrase: &str, salt: &[u8]) -> Result<Zeroizing<[u8; 32]>> {
        if !self.ok() {
            return Err(Error::Internal("a wrapped key has impossible Argon2 settings".into()));
        }
        let params = Params::new(self.memory_kib, self.iterations, self.parallelism, Some(32))
            .map_err(|e| Error::Internal(format!("Argon2 settings: {e}")))?;
        let mut out = Zeroizing::new([0u8; 32]);
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_into(passphrase.as_bytes(), salt, &mut out[..])
            .map_err(|e| Error::Internal(format!("Argon2: {e}")))?;
        Ok(out)
    }
}

/// The `keys` row for the passphrase.
pub(crate) const PASSPHRASE: &str = "passphrase";
/// The `keys` row for the recovery code. Its `kdf` names the reset key it's sealed to.
const RECOVERY: &str = "recovery";
/// The `about` row with the reset key to seal to.
const RESET_KEY: &str = "reset_key";
const KEY_AAD: &[u8] = b"idealos-passwords key v1\0";
const ENTRY_AAD: &[u8] = b"idealos-passwords entry v1\0";

pub struct Vault {
    pub(crate) conn: Connection,
    /// Settings for wrapping a new passphrase.
    kdf: Kdf,
    /// The vault key, while unlocked.
    open: Option<XChaCha20Poly1305>,
}

/// `n` random bytes from the kernel.
pub fn random(n: usize) -> Result<Vec<u8>> {
    let mut bytes = vec![0u8; n];
    getrandom::fill(&mut bytes).map_err(|e| Error::Internal(format!("random bytes: {e}")))?;
    Ok(bytes)
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn nonce_of(bytes: &[u8]) -> Result<XNonce> {
    XNonce::try_from(bytes).map_err(|_| Error::Internal("a nonce is the wrong size".into()))
}

fn cipher(key: &[u8]) -> Result<XChaCha20Poly1305> {
    XChaCha20Poly1305::new_from_slice(key).map_err(|e| Error::Internal(e.to_string()))
}

fn with_prefix(prefix: &[u8], rest: &str) -> Vec<u8> {
    let mut aad = prefix.to_vec();
    aad.extend_from_slice(rest.as_bytes());
    aad
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Check a passphrase that's about to be set.
fn check_new_passphrase(passphrase: &str) -> Result<()> {
    if passphrase.chars().count() < MIN_PASSPHRASE_CHARS {
        return Err(Error::Invalid(format!("a passphrase is at least {MIN_PASSPHRASE_CHARS} characters")));
    }
    if passphrase.len() > MAX_PASSPHRASE_BYTES {
        return Err(Error::Invalid(format!("a passphrase is at most {MAX_PASSPHRASE_BYTES} bytes")));
    }
    Ok(())
}

/// Check a login's fields before it's sealed.
pub fn check_entry(e: &SavedLogin) -> Result<()> {
    let fields = [("title", &e.title), ("username", &e.username), ("password", &e.password)];
    for (name, value) in fields {
        if value.len() > MAX_FIELD_BYTES {
            return Err(Error::Invalid(format!("a login's {name} is at most {MAX_FIELD_BYTES} bytes")));
        }
    }
    if e.otp.as_ref().is_some_and(|o| o.len() > MAX_FIELD_BYTES) {
        return Err(Error::Invalid(format!("a one-time-code setup is at most {MAX_FIELD_BYTES} bytes")));
    }
    if e.notes.len() > MAX_NOTES_BYTES {
        return Err(Error::Invalid(format!("a login's notes are at most {MAX_NOTES_BYTES} bytes")));
    }
    if e.origins.len() > MAX_ORIGINS {
        return Err(Error::Invalid(format!("a login is for at most {MAX_ORIGINS} sites")));
    }
    if e.origins.iter().any(|o| o.len() > MAX_FIELD_BYTES) {
        return Err(Error::Invalid(format!("a site is at most {MAX_FIELD_BYTES} bytes")));
    }
    if e.password.is_empty() {
        return Err(Error::Invalid("a login needs a password".into()));
    }
    Ok(())
}

impl Vault {
    pub fn open(path: &Path, kdf: Kdf) -> Result<Vault> {
        Vault::init(Connection::open(path)?, kdf)
    }

    pub fn open_in_memory(kdf: Kdf) -> Result<Vault> {
        Vault::init(Connection::open_in_memory()?, kdf)
    }

    fn init(conn: Connection, kdf: Kdf) -> Result<Vault> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS keys (
                kind    TEXT PRIMARY KEY,
                kdf     TEXT NOT NULL,
                salt    BLOB NOT NULL,
                nonce   BLOB NOT NULL,
                sealed  BLOB NOT NULL,
                updated INTEGER NOT NULL
            ) STRICT;
            -- `vault`: the vault's random id, so a backup of it is known as its own.
            CREATE TABLE IF NOT EXISTS about (key TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT;
            CREATE TABLE IF NOT EXISTS entries (
                id      TEXT PRIMARY KEY,
                nonce   BLOB NOT NULL,
                sealed  BLOB NOT NULL,
                updated INTEGER NOT NULL
            ) STRICT;",
        )?;
        let vault = Vault { conn, kdf, open: None };
        vault.ensure_id()?;
        Ok(vault)
    }

    pub fn is_set_up(&self) -> Result<bool> {
        Ok(self
            .conn
            .query_row("SELECT 1 FROM keys WHERE kind = ?1", [PASSPHRASE], |_| Ok(()))
            .optional()?
            .is_some())
    }

    pub fn is_locked(&self) -> bool {
        self.open.is_none()
    }

    pub fn lock(&mut self) {
        // XChaCha20Poly1305 zeroes its key when dropped.
        self.open = None;
    }

    /// Make the vault key, wrap it under `passphrase`, and leave the vault unlocked.
    pub fn setup(&mut self, passphrase: &str) -> Result<()> {
        if self.is_set_up()? {
            return Err(Error::AlreadySetUp);
        }
        check_new_passphrase(passphrase)?;
        let key = Zeroizing::new(random(32)?);
        self.wrap(passphrase, &key)?;
        self.keep_for_code(&key);
        self.open = Some(cipher(&key)?);
        Ok(())
    }

    /// Unwrap the vault key with `passphrase`.
    pub fn unlock(&mut self, passphrase: &str) -> Result<()> {
        let key = self.unwrap(passphrase)?;
        self.keep_for_code(&key);
        self.open = Some(cipher(&key)?);
        Ok(())
    }

    /// Re-wrap the vault key under `new`; the logins aren't touched.
    pub fn change_passphrase(&mut self, old: &str, new: &str) -> Result<()> {
        check_new_passphrase(new)?;
        let key = self.unwrap(old)?;
        self.wrap(new, &key)?;
        self.keep_for_code(&key);
        self.open = Some(cipher(&key)?);
        Ok(())
    }

    /// Let the recovery code with this reset key reset the passphrase, from when the
    /// vault is next opened.
    pub fn set_reset_key(&self, key: &ResetKey) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO about (key, value) VALUES (?1, ?2)",
            [RESET_KEY, &key.to_hex()],
        )?;
        Ok(())
    }

    /// The reset key the vault was told to seal to.
    fn reset_key(&self) -> Result<Option<ResetKey>> {
        let key: Option<String> = self
            .conn
            .query_row("SELECT value FROM about WHERE key = ?1", [RESET_KEY], |r| r.get(0))
            .optional()?;
        Ok(key.and_then(|k| ResetKey::from_hex(&k)))
    }

    /// Whether a recovery code can reset the passphrase; for a vault not set up yet,
    /// whether one will.
    pub fn can_reset(&self) -> Result<bool> {
        if !self.is_set_up()? {
            return Ok(self.reset_key()?.is_some());
        }
        Ok(self
            .conn
            .query_row("SELECT EXISTS (SELECT 1 FROM keys WHERE kind = ?1)", [RECOVERY], |r| r.get(0))?)
    }

    /// Set a new passphrase with the recovery code `typed`, and leave the vault
    /// unlocked. The logins aren't touched.
    pub fn reset_passphrase(&mut self, typed: &str, new: &str) -> Result<()> {
        if !self.is_set_up()? {
            return Err(Error::NotSetUp);
        }
        type Row = (Vec<u8>, Vec<u8>, Vec<u8>);
        let row: Option<Row> = self
            .conn
            .query_row("SELECT salt, nonce, sealed FROM keys WHERE kind = ?1", [RECOVERY], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?;
        let (ephemeral, nonce, sealed) = row.ok_or(Error::NoCode)?;
        check_new_passphrase(new)?;
        let code = RecoveryCode::parse(typed).map_err(|e| Error::WrongCode(e.to_string()))?;
        let damaged = |_| Error::Internal("the key sealed for the recovery code is damaged".into());
        let sealed = Sealed {
            ephemeral: ephemeral.try_into().map_err(damaged)?,
            nonce: nonce.try_into().map_err(damaged)?,
            sealed,
        };
        let key =
            code.open_sealed(&sealed, &with_prefix(KEY_AAD, RECOVERY)).filter(|k| k.len() == 32).ok_or_else(
                || Error::WrongCode("that isn't the recovery code this vault was set up with".into()),
            )?;
        self.wrap(new, &key)?;
        self.open = Some(cipher(&key)?);
        Ok(())
    }

    /// [`Vault::wrap_for_code`], where failing mustn't keep the vault shut.
    fn keep_for_code(&self, key: &[u8]) {
        if let Err(e) = self.wrap_for_code(key) {
            log::error!("passwordsd: the recovery code can't reset the passphrase: {e}");
        }
    }

    /// Seal the vault key to the reset key, unless it is already.
    fn wrap_for_code(&self, key: &[u8]) -> Result<()> {
        let Some(to) = self.reset_key()? else { return Ok(()) };
        let kdf = format!("x25519 {}", to.to_hex());
        let have: Option<String> = self
            .conn
            .query_row("SELECT kdf FROM keys WHERE kind = ?1", [RECOVERY], |r| r.get(0))
            .optional()?;
        if have.as_ref() == Some(&kdf) {
            return Ok(());
        }
        let s = backup_crypto::reset::seal(&to, key, &with_prefix(KEY_AAD, RECOVERY))
            .ok_or_else(|| Error::Internal("the recovery code's reset key is unusable".into()))?;
        self.conn.execute(
            "INSERT OR REPLACE INTO keys (kind, kdf, salt, nonce, sealed, updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![RECOVERY, kdf, &s.ephemeral[..], &s.nonce[..], s.sealed, now_ms()],
        )?;
        Ok(())
    }

    fn wrap(&self, passphrase: &str, key: &[u8]) -> Result<()> {
        let salt = random(16)?;
        let wrapping = self.kdf.derive(passphrase, &salt)?;
        let nonce = random(24)?;
        let sealed = cipher(&wrapping[..])?
            .encrypt(&nonce_of(&nonce)?, Payload { msg: key, aad: &with_prefix(KEY_AAD, PASSPHRASE) })
            .map_err(|_| Error::Internal("sealing the vault key failed".into()))?;
        let kdf = serde_json::to_string(&self.kdf).expect("plain struct");
        self.conn.execute(
            "INSERT INTO keys (kind, kdf, salt, nonce, sealed, updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (kind) DO UPDATE SET kdf = excluded.kdf, salt = excluded.salt,
                nonce = excluded.nonce, sealed = excluded.sealed, updated = excluded.updated",
            params![PASSPHRASE, kdf, salt, nonce, sealed, now_ms()],
        )?;
        Ok(())
    }

    fn unwrap(&self, passphrase: &str) -> Result<Zeroizing<Vec<u8>>> {
        type Row = (String, Vec<u8>, Vec<u8>, Vec<u8>);
        let row: Option<Row> = self
            .conn
            .query_row("SELECT kdf, salt, nonce, sealed FROM keys WHERE kind = ?1", [PASSPHRASE], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .optional()?;
        let (kdf, salt, nonce, sealed) = row.ok_or(Error::NotSetUp)?;
        let kdf: Kdf = serde_json::from_str(&kdf)
            .map_err(|e| Error::Internal(format!("a wrapped key's settings: {e}")))?;
        if passphrase.len() > MAX_PASSPHRASE_BYTES {
            return Err(Error::WrongPassphrase);
        }
        let wrapping = kdf.derive(passphrase, &salt)?;
        let key = cipher(&wrapping[..])?
            .decrypt(&nonce_of(&nonce)?, Payload { msg: &sealed, aad: &with_prefix(KEY_AAD, PASSPHRASE) })
            .map_err(|_| Error::WrongPassphrase)?;
        let key = Zeroizing::new(key);
        if key.len() != 32 {
            return Err(Error::Internal("the vault key is the wrong size".into()));
        }
        Ok(key)
    }

    fn cipher(&self) -> Result<&XChaCha20Poly1305> {
        self.open.as_ref().ok_or(Error::Locked)
    }

    /// A new login id: 16 random bytes in hex.
    pub fn new_id() -> Result<String> {
        Ok(hex(&random(16)?))
    }

    /// Seal and store every one of `entries`, or if one can't be, none.
    pub fn save_all<'a>(&mut self, entries: impl Iterator<Item = &'a SavedLogin>) -> Result<()> {
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        let saved = entries.into_iter().try_for_each(|e| self.save(e));
        let end = if saved.is_ok() { "COMMIT" } else { "ROLLBACK" };
        let ended = self.conn.execute_batch(end).map_err(Error::from);
        saved.and(ended)
    }

    /// Seal and store `entry`, replacing any login with its id.
    pub fn save(&mut self, entry: &SavedLogin) -> Result<()> {
        check_entry(entry)?;
        let cipher = self.cipher()?;
        let exists: bool = self
            .conn
            .query_row("SELECT 1 FROM entries WHERE id = ?1", [&entry.id], |_| Ok(()))
            .optional()?
            .is_some();
        if !exists {
            let count: i64 = self.conn.query_row("SELECT count(*) FROM entries", [], |r| r.get(0))?;
            if count as usize >= MAX_ENTRIES {
                return Err(Error::Invalid(format!("the vault holds at most {MAX_ENTRIES} logins")));
            }
        }
        let plain = Zeroizing::new(serde_json::to_vec(entry).expect("plain struct"));
        let nonce = random(24)?;
        let sealed = cipher
            .encrypt(&nonce_of(&nonce)?, Payload { msg: &plain, aad: &with_prefix(ENTRY_AAD, &entry.id) })
            .map_err(|_| Error::Internal("sealing failed".into()))?;
        self.conn.execute(
            "INSERT INTO entries (id, nonce, sealed, updated) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (id) DO UPDATE SET nonce = excluded.nonce, sealed = excluded.sealed, updated = excluded.updated",
            params![entry.id, nonce, sealed, now_ms()],
        )?;
        Ok(())
    }

    fn unseal(&self, id: &str, nonce: &[u8], sealed: &[u8]) -> Result<SavedLogin> {
        let plain = self
            .cipher()?
            .decrypt(&nonce_of(nonce)?, Payload { msg: sealed, aad: &with_prefix(ENTRY_AAD, id) })
            .map_err(|_| Error::Internal(format!("login {id} won't open (a different key, or damaged)")))?;
        let plain = Zeroizing::new(plain);
        serde_json::from_slice(&plain).map_err(|e| Error::Internal(format!("login {id}: {e}")))
    }

    pub fn get(&self, id: &str) -> Result<SavedLogin> {
        self.cipher()?;
        let (nonce, sealed): (Vec<u8>, Vec<u8>) = self
            .conn
            .query_row("SELECT nonce, sealed FROM entries WHERE id = ?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?
            .ok_or(Error::NotFound)?;
        self.unseal(id, &nonce, &sealed)
    }

    /// Every login, opened.
    pub fn all(&self) -> Result<Vec<SavedLogin>> {
        self.cipher()?;
        let mut stmt = self.conn.prepare_cached("SELECT id, nonce, sealed FROM entries")?;
        let rows: Vec<(String, Vec<u8>, Vec<u8>)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        rows.iter().map(|(id, nonce, sealed)| self.unseal(id, nonce, sealed)).collect()
    }

    /// Every login without its password, sorted by title.
    pub fn list(&self) -> Result<Vec<LoginSummary>> {
        Ok(summaries(self.all()?.into_iter()))
    }

    /// The logins for exactly `origin` (already normalised), and those for another
    /// address of its site ([`crate::site::related`]), with only those addresses.
    /// Each is sorted by title.
    pub fn matches(&self, origin: &str) -> Result<SavedLoginsResult> {
        let (exact, others): (Vec<_>, Vec<_>) =
            self.all()?.into_iter().partition(|e| e.origins.iter().any(|o| o == origin));
        let related = others.into_iter().filter_map(|mut e| {
            e.origins.retain(|o| related(o, origin));
            (!e.origins.is_empty()).then_some(e)
        });
        Ok(SavedLoginsResult { entries: summaries(exact.into_iter()), related: summaries(related) })
    }

    /// Remove a login; removing one that isn't there is fine.
    pub fn delete(&mut self, id: &str) -> Result<()> {
        self.cipher()?;
        self.conn.execute("DELETE FROM entries WHERE id = ?1", [id])?;
        Ok(())
    }
}

pub fn summary(e: &SavedLogin) -> LoginSummary {
    LoginSummary {
        id: e.id.clone(),
        title: e.title.clone(),
        origins: e.origins.clone(),
        username: e.username.clone(),
        modified: e.modified,
        last_used: e.last_used,
    }
}

fn summaries(entries: impl Iterator<Item = SavedLogin>) -> Vec<LoginSummary> {
    let mut out: Vec<LoginSummary> = entries.map(|e| summary(&e)).collect();
    out.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()).then_with(|| a.id.cmp(&b.id)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_recovery_code_resets_a_forgotten_passphrase() {
        let code = RecoveryCode::generate();
        let words = code.words().join(" ");
        let mut v = Vault::open_in_memory(Kdf::TEST).unwrap();
        assert!(matches!(v.reset_passphrase(&words, "battery staple"), Err(Error::NotSetUp)));
        v.setup("correct horse").unwrap();
        v.save(&entry("a", "A", "https://a.example", "pw")).unwrap();
        assert!(!v.can_reset().unwrap());
        assert!(matches!(v.reset_passphrase(&words, "battery staple"), Err(Error::NoCode)));

        // Told of the code while set up already: it counts from the next unlock.
        v.set_reset_key(&code.reset_key()).unwrap();
        assert!(!v.can_reset().unwrap());
        v.lock();
        v.unlock("correct horse").unwrap();
        assert!(v.can_reset().unwrap());
        v.lock();

        let other = RecoveryCode::generate().words().join(" ");
        assert!(matches!(v.reset_passphrase(&other, "battery staple"), Err(Error::WrongCode(_))));
        assert!(matches!(v.reset_passphrase("apple", "battery staple"), Err(Error::WrongCode(_))));
        assert!(matches!(v.reset_passphrase(&words, "short"), Err(Error::Invalid(_))));
        assert!(v.is_locked());
        v.reset_passphrase(&words, "battery staple").unwrap();
        assert_eq!(v.get("a").unwrap().password, "pw");
        v.lock();
        assert!(matches!(v.unlock("correct horse"), Err(Error::WrongPassphrase)));
        v.unlock("battery staple").unwrap();

        // A new recovery code takes over from the old one.
        let newer = RecoveryCode::generate();
        v.set_reset_key(&newer.reset_key()).unwrap();
        v.unlock("battery staple").unwrap();
        assert!(matches!(v.reset_passphrase(&words, "another one"), Err(Error::WrongCode(_))));
        v.reset_passphrase(&newer.words().join(" "), "another one").unwrap();
    }

    fn entry(id: &str, title: &str, origin: &str, password: &str) -> SavedLogin {
        SavedLogin {
            id: id.into(),
            title: title.into(),
            origins: vec![origin.into()],
            username: "josh".into(),
            password: password.into(),
            notes: String::new(),
            otp: None,
            created: 1,
            modified: 1,
            last_used: None,
        }
    }

    #[test]
    fn set_up_lock_and_unlock() {
        let mut v = Vault::open_in_memory(Kdf::TEST).unwrap();
        assert!(!v.is_set_up().unwrap());
        assert!(matches!(v.unlock("anything at all"), Err(Error::NotSetUp)));
        assert!(matches!(v.setup("short"), Err(Error::Invalid(_))));
        v.setup("correct horse").unwrap();
        assert!(!v.is_locked(), "setting up leaves it unlocked");
        assert!(matches!(v.setup("another one"), Err(Error::AlreadySetUp)));
        v.save(&entry("a", "Bluesky", "https://bsky.app", "pw-1")).unwrap();

        v.lock();
        assert!(matches!(v.list(), Err(Error::Locked)));
        assert!(matches!(v.get("a"), Err(Error::Locked)));
        assert!(matches!(v.save(&entry("b", "x", "https://x.com", "p")), Err(Error::Locked)));
        assert!(matches!(v.unlock("wrong horse"), Err(Error::WrongPassphrase)));
        v.unlock("correct horse").unwrap();
        assert_eq!(v.get("a").unwrap().password, "pw-1");
    }

    #[test]
    fn a_new_passphrase_rewraps_the_same_key() {
        let mut v = Vault::open_in_memory(Kdf::TEST).unwrap();
        v.setup("first passphrase").unwrap();
        v.save(&entry("a", "Google", "https://accounts.google.com", "pw")).unwrap();
        assert!(matches!(
            v.change_passphrase("not it at all", "second passphrase"),
            Err(Error::WrongPassphrase)
        ));
        assert!(matches!(v.change_passphrase("first passphrase", "short"), Err(Error::Invalid(_))));
        v.change_passphrase("first passphrase", "second passphrase").unwrap();
        v.lock();
        assert!(matches!(v.unlock("first passphrase"), Err(Error::WrongPassphrase)));
        v.unlock("second passphrase").unwrap();
        assert_eq!(v.get("a").unwrap().password, "pw", "logins open under the old key");
    }

    #[test]
    fn logins_are_sealed_and_bound_to_their_ids() {
        let mut v = Vault::open_in_memory(Kdf::TEST).unwrap();
        v.setup("correct horse").unwrap();
        v.save(&entry("a", "Bluesky", "https://bsky.app", "s3cret-pw")).unwrap();
        v.save(&entry("b", "accounts", "https://accounts.google.com", "other")).unwrap();

        // Nothing readable on disk: not the password, the site or the username.
        let mut stmt = v.conn.prepare("SELECT sealed FROM entries").unwrap();
        let blobs: Vec<Vec<u8>> = stmt.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
        drop(stmt);
        for blob in &blobs {
            for needle in [&b"s3cret-pw"[..], b"bsky", b"josh"] {
                assert!(!blob.windows(needle.len()).any(|w| w == needle));
            }
        }
        let key: Vec<u8> = v.conn.query_row("SELECT sealed FROM keys", [], |r| r.get(0)).unwrap();
        assert_eq!(key.len(), 32 + 16, "the wrapped key and its tag");

        // A login moved to another id won't open.
        v.conn.execute("DELETE FROM entries WHERE id = 'b'", []).unwrap();
        v.conn.execute("UPDATE entries SET id = 'b'", []).unwrap();
        assert!(matches!(v.get("b"), Err(Error::Internal(_))));
    }

    #[test]
    fn list_and_matches_leave_out_passwords_and_sort_by_title() {
        let mut v = Vault::open_in_memory(Kdf::TEST).unwrap();
        v.setup("correct horse").unwrap();
        v.save(&entry("1", "zeta", "https://bsky.app", "p")).unwrap();
        v.save(&entry("2", "Alpha", "https://accounts.google.com", "p")).unwrap();
        v.save(&entry("3", "beta", "https://bsky.app", "p")).unwrap();
        let titles: Vec<String> = v.list().unwrap().into_iter().map(|s| s.title).collect();
        assert_eq!(titles, ["Alpha", "beta", "zeta"]);
        let ids: Vec<String> =
            v.matches("https://bsky.app").unwrap().entries.into_iter().map(|s| s.id).collect();
        assert_eq!(ids, ["3", "1"]);
        assert!(v.matches("http://bsky.app").unwrap().entries.is_empty(), "the scheme is part of the origin");
        v.delete("3").unwrap();
        v.delete("missing").unwrap();
        assert_eq!(v.matches("https://bsky.app").unwrap().entries.len(), 1);
    }

    #[test]
    fn fields_are_limited() {
        let mut v = Vault::open_in_memory(Kdf::TEST).unwrap();
        v.setup("correct horse").unwrap();
        let mut e = entry("a", "t", "https://x.com", "p");
        e.notes = "n".repeat(MAX_NOTES_BYTES + 1);
        assert!(matches!(v.save(&e), Err(Error::Invalid(_))));
        let mut e = entry("a", "t", "https://x.com", "");
        assert!(matches!(v.save(&e), Err(Error::Invalid(_))));
        e.password = "p".repeat(MAX_FIELD_BYTES + 1);
        assert!(matches!(v.save(&e), Err(Error::Invalid(_))));
    }

    #[test]
    fn stored_kdf_settings_are_checked() {
        let mut v = Vault::open_in_memory(Kdf::TEST).unwrap();
        v.setup("correct horse").unwrap();
        v.lock();
        v.conn
            .execute(
                r#"UPDATE keys SET kdf = '{"memory_kib":4294967295,"iterations":1,"parallelism":1}'"#,
                [],
            )
            .unwrap();
        assert!(matches!(v.unlock("correct horse"), Err(Error::Internal(_))));
    }
}
