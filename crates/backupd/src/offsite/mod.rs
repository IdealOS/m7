//! Offsite backup (#144): the database, document by document, and its blobs, encrypted
//! on the device and sent to a backup server (`docs/backup-server.md`) whose address
//! is a setting, so anyone can run their own.
//!
//! - [`set_up`] makes a recovery code and a vault key, enrols the code's signing key
//!   with the server's invite code, and uploads the key file (`docs/backup-encryption.md`).
//!   The service keeps the keys in secretsd ([`Keys`]) and shows the code once.
//!   [`join`] adds another device to that vault: it enrols a key of its own and
//!   opens the vault key with the recovery code, so the devices can sync ([`sync`]).
//! - [`run::back_up`] sends what changed since the last backup: new documents' and
//!   edits' pieces and new blobs ([`format`]), then a manifest. Mail is left out by
//!   default ([`left_out`]): Gmail still holds it, and it's most of the database.
//! - [`state`] remembers what's uploaded, so a backup asks the server nothing about
//!   pieces it has sent, and a backup cut short carries on where it stopped.
//! - [`files`] lets the vault's devices find and download the files of synced documents.
//! - [`removing`] has the server's copies of files the user erased everywhere removed.
//! - [`restore`] rebuilds a database and its blobs from a backup, and tests one by
//!   doing that in a scratch directory and comparing it with the live database.
//!
//! Blocking work throughout (HTTP, SQLite, files); the service runs it on a blocking
//! thread.

pub mod client;
pub mod files;
pub mod format;
pub mod removing;
pub mod restore;
pub mod run;
pub mod state;
pub mod sync;

use std::time::Duration;

use backup_crypto::{KdfParams, KeyFile, RecoveryCode, VaultKey};
use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use client::Client;

/// The document types a backup leaves out: chat, always, and mail unless asked for, which
/// Gmail holds.
pub fn left_out(mail: bool) -> Vec<String> {
    let mail = if mail { &protocol::mail::TYPES[..] } else { &[] };
    [mail, &protocol::chat::TYPES].concat().into_iter().map(String::from).collect()
}
/// How often an automatic offsite backup runs.
pub const EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// After a failed automatic backup, how long until the next try.
pub const RETRY: Duration = Duration::from_secs(60 * 60);
/// How often the record of uploads is checked against the server's listing.
pub const VERIFY_EVERY: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// The upload rate unless set otherwise: 1 MB/s (8 Mbit/s), to leave a home
/// connection room for everything else.
pub const DEFAULT_LIMIT: u64 = 1_000_000;
/// The secret backupd keeps the server's address and its keys in.
pub const SECRET: &str = "offsite";

/// Why offsite work failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The server couldn't be reached, or the connection dropped.
    Network(String),
    /// The server refused the key (revoked, or never enrolled) or the invite code.
    Refused(String),
    /// The vault's quota is used up.
    Full(String),
    /// The server answered something unexpected.
    Server(String),
    /// Part of a backup on the server, the object `object`, is missing or isn't what was
    /// sent.
    Damaged { object: String, why: String },
    /// Something on the device: reading the database or a blob, the record.
    Local(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::Network(m)
            | Error::Refused(m)
            | Error::Full(m)
            | Error::Server(m)
            | Error::Damaged { why: m, .. }
            | Error::Local(m) => f.write_str(m),
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// The server and the keys for it, as kept in secretsd ([`SECRET`]).
pub struct Keys {
    pub server: String,
    pub signing: SigningKey,
    pub vault: VaultKey,
}

#[derive(Serialize, Deserialize)]
struct StoredKeys {
    server: String,
    signing_key: String,
    vault_key: String,
}

impl Keys {
    /// As a secret's value.
    pub fn to_secret(&self) -> serde_json::Value {
        let keys = StoredKeys {
            server: self.server.clone(),
            signing_key: hex::encode(self.signing.to_bytes()),
            vault_key: hex::encode(*self.vault.to_bytes()),
        };
        serde_json::to_value(keys).expect("keys serialize")
    }

    pub fn from_secret(value: &serde_json::Value) -> Option<Keys> {
        let keys: StoredKeys = serde_json::from_value(value.clone()).ok()?;
        let decode = |s: &str| -> Option<Zeroizing<[u8; 32]>> {
            let mut out = Zeroizing::new([0u8; 32]);
            hex::decode_to_slice(s, &mut out[..]).ok()?;
            Some(out)
        };
        Some(Keys {
            server: keys.server,
            signing: SigningKey::from_bytes(&*decode(&keys.signing_key)?),
            vault: VaultKey::from_bytes(*decode(&keys.vault_key)?),
        })
    }

    pub fn client(&self, limit: u64) -> Client {
        Client::new(&self.server, self.signing.clone(), limit)
    }
}

/// Set up offsite backup to the server at `server` with its invite code `invite`,
/// enrolling as `name`. Returns the keys to keep and the recovery code to show, once.
/// `kdf` is [`KdfParams::DEFAULT`] but in tests.
///
/// The server must be `https://`: everything sent is encrypted, but the requests'
/// signatures could be replayed for a few minutes, and the server's answers trusted.
/// Tests, with a server on a local port, pass `allow_http`.
pub fn set_up(
    server: &str,
    invite: &str,
    name: &str,
    kdf: KdfParams,
    allow_http: bool,
) -> Result<(Keys, RecoveryCode)> {
    let server = checked_server(server, allow_http)?;
    let code = RecoveryCode::generate();
    let vault = VaultKey::generate();
    let client = Client::new(&server, code.signing_key(), 0);
    client.check()?;
    client.enrol(invite.trim(), name)?;
    let key_file = KeyFile::seal(&vault, &code, kdf, now_secs()).to_json();
    client.put("manifests", &code.key_file_name(), &key_file)?;
    Ok((Keys { server, signing: code.signing_key(), vault }, code))
}

/// Join a vault another device set up, as `name`: enrol a new key of this device's
/// with an invite code to the same vault, then fetch the vault's key file and open it
/// with the recovery code the first device showed. Returns the keys to keep.
pub fn join(server: &str, invite: &str, recovery: &str, name: &str, allow_http: bool) -> Result<Keys> {
    let server = checked_server(server, allow_http)?;
    let code = RecoveryCode::parse(recovery)
        .map_err(|e| Error::Local(format!("that isn't a recovery code: {e}")))?;
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|e| Error::Local(format!("the system's random source: {e}")))?;
    let signing = SigningKey::from_bytes(&seed);
    let client = Client::new(&server, signing.clone(), 0);
    client.check()?;
    client.enrol(invite.trim(), name)?;
    let file = client.get("manifests", &code.key_file_name(), 1 << 20)?.ok_or_else(|| {
        Error::Local("the vault has no key file for that recovery code: is the code this vault's?".into())
    })?;
    let vault = KeyFile::from_json(&file)
        .and_then(|f| f.open(&code))
        .map_err(|e| Error::Local(format!("opening the vault key: {e}")))?;
    Ok(Keys { server, signing, vault })
}

/// Check that `typed` is the recovery code of the vault `keys` are for: that it opens the
/// key file on the server. Returns the code.
pub fn check_code(keys: &Keys, typed: &str) -> Result<RecoveryCode> {
    let code = RecoveryCode::parse(typed).map_err(|e| Error::Local(e.to_string()))?;
    let wrong = || Error::Local("that's a recovery code, but not the one for these backups".into());
    let file = keys.client(0).get("manifests", &code.key_file_name(), 1 << 20)?.ok_or_else(wrong)?;
    let vault = KeyFile::from_json(&file)
        .and_then(|f| f.open(&code))
        .map_err(|e| Error::Local(format!("opening the vault key: {e}")))?;
    if *vault.to_bytes() != *keys.vault.to_bytes() {
        return Err(wrong());
    }
    Ok(code)
}

/// The server's address, trimmed, if it's `https://` (or `http://` in tests).
fn checked_server(server: &str, allow_http: bool) -> Result<String> {
    let server = server.trim().trim_end_matches('/');
    let https = server.starts_with("https://") && server.len() > "https://".len();
    let http = allow_http && server.starts_with("http://");
    if !(https || http) {
        return Err(Error::Local(format!(
            "the backup server's address must start with https://, not {server:?}"
        )));
    }
    Ok(server.to_owned())
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_servers_unless_a_test_says_so() {
        for bad in ["http://backup.example.com", "backup.example.com", "https://", "ftp://x"] {
            let err = set_up(bad, "CODE", "pi", KdfParams::DEFAULT, false).err().unwrap();
            assert!(matches!(&err, Error::Local(m) if m.contains("https://")), "{bad}: {err:?}");
        }
        // Allowed, it gets as far as trying to connect (nothing listens on port 9).
        let err = set_up("http://127.0.0.1:9", "CODE", "pi", KdfParams::DEFAULT, true).err().unwrap();
        assert!(matches!(err, Error::Network(_)), "{err:?}");
    }

    #[test]
    fn keys_survive_being_kept_as_a_secret() {
        let keys = Keys {
            server: "https://backup.example.com".into(),
            signing: SigningKey::from_bytes(&[3; 32]),
            vault: VaultKey::from_bytes([4; 32]),
        };
        let back = Keys::from_secret(&keys.to_secret()).unwrap();
        assert_eq!(back.server, keys.server);
        assert_eq!(back.signing.to_bytes(), keys.signing.to_bytes());
        assert_eq!(*back.vault.to_bytes(), *keys.vault.to_bytes());
        assert!(Keys::from_secret(&serde_json::json!({"server": "x"})).is_none());
    }
}
