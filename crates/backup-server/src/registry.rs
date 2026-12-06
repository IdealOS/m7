//! Vaults, credentials and invites: `registry.json` in the data directory.
//!
//! A **vault** is one person's backup space, with a quota. Its devices share it, so a
//! blob two devices back up is stored once. A **credential** is an Ed25519 public key
//! enrolled in a vault with a role: `device` (add and read) or `admin` (also delete).
//! An **invite** is a one-time code, made on the server (`backup-server invite`), that a
//! device trades for a credential (`POST /v1/enrol`); only its SHA-256 is kept.
//!
//! The file is small and changes rarely. Both the CLI and the running server write it,
//! so every change takes `registry.lock`, re-reads the file, and replaces it atomically
//! ([`RegistryFile::update`]). The server re-reads it when its modification time or
//! size changes ([`RegistryCache`]), so a revoke from the CLI applies to the next request.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Adds objects and manifests and reads its vault's. Can never delete or overwrite.
    Device,
    /// Also deletes: pruning (#147) runs with an admin credential.
    Admin,
}

impl Role {
    pub fn parse(s: &str) -> Option<Role> {
        match s {
            "device" => Some(Role::Device),
            "admin" => Some(Role::Admin),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Role::Device => "device",
            Role::Admin => "admin",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Vault {
    pub name: String,
    /// Bytes the vault may hold, objects and manifests together.
    pub quota: u64,
    pub created: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Credential {
    pub vault: String,
    pub role: Role,
    pub name: String,
    pub created: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked: Option<u64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Invite {
    /// SHA-256 of the code, normalized ([`normalize_code`]).
    pub code_sha256: String,
    pub vault: String,
    pub role: Role,
    /// The credential's name, unless the device gives one.
    pub name: String,
    pub expires: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Registry {
    #[serde(default)]
    pub vaults: BTreeMap<String, Vault>,
    /// By public key, hex.
    #[serde(default)]
    pub credentials: BTreeMap<String, Credential>,
    #[serde(default)]
    pub invites: Vec<Invite>,
}

impl Registry {
    /// The live credential for a key: enrolled, not revoked, in a vault that exists.
    pub fn credential(&self, key: &str) -> Option<(&Credential, &Vault)> {
        let credential = self.credentials.get(key).filter(|c| c.revoked.is_none())?;
        Some((credential, self.vaults.get(&credential.vault)?))
    }

    /// Credentials whose key starts with `prefix` (the CLI accepts a prefix).
    pub fn keys_starting(&self, prefix: &str) -> Vec<String> {
        self.credentials.keys().filter(|k| k.starts_with(prefix)).cloned().collect()
    }
}

/// Why [`RegistryFile::update`] failed.
#[derive(Debug)]
pub enum UpdateError {
    Io(io::Error),
    /// The change itself was refused (an unknown invite code, say).
    Refused(String),
}

impl From<io::Error> for UpdateError {
    fn from(e: io::Error) -> Self {
        UpdateError::Io(e)
    }
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpdateError::Io(e) => write!(f, "{e}"),
            UpdateError::Refused(why) => write!(f, "{why}"),
        }
    }
}

/// `registry.json` and its lock, in a data directory.
#[derive(Clone, Debug)]
pub struct RegistryFile {
    path: PathBuf,
    lock: PathBuf,
}

impl RegistryFile {
    pub fn new(data: &Path) -> RegistryFile {
        RegistryFile { path: data.join("registry.json"), lock: data.join("registry.lock") }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The registry as it is on disk (empty if there's no file yet).
    pub fn load(&self) -> io::Result<Registry> {
        match fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| {
                io::Error::new(io::ErrorKind::InvalidData, format!("{}: {e}", self.path.display()))
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Registry::default()),
            Err(e) => Err(e),
        }
    }

    /// Change the registry under its lock: read it, let `change` edit it (dropping
    /// expired invites first), and write it back atomically if `change` succeeded.
    pub fn update<T>(
        &self,
        now: u64,
        change: impl FnOnce(&mut Registry) -> Result<T, String>,
    ) -> Result<T, UpdateError> {
        let lock = OpenOptions::new().create(true).truncate(false).write(true).open(&self.lock)?;
        lock.lock()?;
        let mut registry = self.load()?;
        registry.invites.retain(|invite| invite.expires > now);
        let result = change(&mut registry).map_err(UpdateError::Refused)?;
        self.write(&registry)?;
        Ok(result) // the lock goes with `lock`
    }

    fn write(&self, registry: &Registry) -> io::Result<()> {
        let tmp = self.path.with_extension("json.tmp");
        let mut file = File::create(&tmp)?;
        file.write_all(&serde_json::to_vec_pretty(registry).map_err(io::Error::other)?)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        fs::rename(&tmp, &self.path)?;
        if let Some(dir) = self.path.parent() {
            File::open(dir)?.sync_all()?;
        }
        Ok(())
    }

    fn stamp(&self) -> Option<Stamp> {
        let meta = fs::metadata(&self.path).ok()?;
        Some((meta.modified().ok()?, meta.len()))
    }
}

/// The running server's copy of the registry, re-read when the file changes.
pub struct RegistryCache {
    file: RegistryFile,
    cached: Mutex<(Option<Stamp>, Arc<Registry>)>,
}

/// What tells the server the file changed: its modification time and size.
type Stamp = (SystemTime, u64);

impl RegistryCache {
    pub fn new(file: RegistryFile) -> io::Result<RegistryCache> {
        let stamp = file.stamp();
        let registry = Arc::new(file.load()?);
        Ok(RegistryCache { file, cached: Mutex::new((stamp, registry)) })
    }

    pub fn file(&self) -> &RegistryFile {
        &self.file
    }

    /// The registry, re-read first if the file changed since. If it can't be read (a
    /// half-edited file put there by hand), the last good copy stays in use.
    pub fn current(&self) -> Arc<Registry> {
        let stamp = self.file.stamp();
        let mut cached = self.cached.lock().unwrap_or_else(|e| e.into_inner());
        if stamp != cached.0 {
            match self.file.load() {
                Ok(registry) => *cached = (stamp, Arc::new(registry)),
                Err(e) => log::error!("keeping the last good registry: {e}"),
            }
        }
        cached.1.clone()
    }
}

/// A new random id (a vault's): 16 bytes, hex.
pub fn new_id() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the system's random source");
    hex::encode(bytes)
}

const CODE_ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ"; // Crockford's base32

/// A new invite code: 20 base32 characters (100 bits) in groups of five, to type in.
pub fn new_code() -> String {
    let mut bytes = [0u8; 20];
    getrandom::fill(&mut bytes).expect("the system's random source");
    let chars: Vec<char> = bytes.iter().map(|b| CODE_ALPHABET[(b & 31) as usize] as char).collect();
    chars.chunks(5).map(|group| group.iter().collect::<String>()).collect::<Vec<_>>().join("-")
}

/// A code as typed, made comparable: case, dashes and spaces ignored, and the letters
/// Crockford's base32 leaves out read as the digits they look like.
pub fn normalize_code(code: &str) -> String {
    code.chars()
        .filter(|c| !matches!(c, '-' | ' '))
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            other => other,
        })
        .collect()
}

pub fn code_sha256(code: &str) -> String {
    protocol::sha256::hex(normalize_code(code).as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_survive_how_people_type_them() {
        let code = new_code();
        assert_eq!(code.len(), 23);
        let typed = code.to_lowercase().replace('-', " ").replace('0', "o").replace('1', "l");
        assert_eq!(code_sha256(&typed), code_sha256(&code));
        assert_ne!(code_sha256(&new_code()), code_sha256(&code));
    }

    #[test]
    fn updates_are_kept_and_refusals_change_nothing() {
        let dir = std::env::temp_dir().join(format!("backup-registry-{}", new_id()));
        fs::create_dir_all(&dir).unwrap();
        let file = RegistryFile::new(&dir);
        assert_eq!(file.load().unwrap(), Registry::default());

        file.update(10, |r| {
            r.vaults.insert("v".into(), Vault { name: "home".into(), quota: 100, created: 10 });
            r.invites.push(Invite {
                code_sha256: "a".into(),
                vault: "v".into(),
                role: Role::Device,
                name: "pi".into(),
                expires: 20,
            });
            Ok(())
        })
        .unwrap();
        let refused = file.update(11, |r| {
            r.vaults.clear();
            Err::<(), _>("no".to_string())
        });
        assert!(matches!(refused, Err(UpdateError::Refused(why)) if why == "no"));
        assert_eq!(file.load().unwrap().vaults.len(), 1);

        // Expired invites go with the next change.
        file.update(20, |_| Ok(())).unwrap();
        assert!(file.load().unwrap().invites.is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_cache_sees_changes_made_elsewhere() {
        let dir = std::env::temp_dir().join(format!("backup-registry-{}", new_id()));
        fs::create_dir_all(&dir).unwrap();
        let cache = RegistryCache::new(RegistryFile::new(&dir)).unwrap();
        assert!(cache.current().vaults.is_empty());
        RegistryFile::new(&dir)
            .update(1, |r| {
                r.vaults.insert("v".into(), Vault { name: "home".into(), quota: 1, created: 1 });
                Ok(())
            })
            .unwrap();
        assert_eq!(cache.current().vaults.len(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }
}
