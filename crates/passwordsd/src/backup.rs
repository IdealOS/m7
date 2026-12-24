//! The vault in a backup: its wrapped keys and sealed logins, as they're stored.
//!
//! Nothing here needs the vault unlocked, or could read it: a backup opens only with
//! the passphrase, as the vault does. backupd [`read`]s it straight from the vault's
//! file, so it's backed up whether or not passwordsd runs, and gives one back with
//! passwordsd's `restore` ([`Vault::restore`]).

use std::path::Path;

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::store::{Error, Result, Vault, random};

const FORMAT: &str = "idealos-passwords-vault";
const VERSION: u32 = 1;
/// The most a backed-up vault takes; one with every login as long as allowed can't be.
const MAX_BYTES: u64 = 256 << 20;

/// A whole vault, sealed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sealed {
    pub format: String,
    pub version: u32,
    /// The vault's id: the same one means the same vault key.
    pub vault: String,
    pub keys: Vec<Key>,
    pub entries: Vec<Entry>,
}

/// A row of `keys`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Key {
    pub kind: String,
    pub kdf: String,
    #[serde(with = "hex_bytes")]
    pub salt: Vec<u8>,
    #[serde(with = "hex_bytes")]
    pub nonce: Vec<u8>,
    #[serde(with = "hex_bytes")]
    pub sealed: Vec<u8>,
    pub updated: i64,
}

/// A row of `entries`: one login.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    #[serde(with = "hex_bytes")]
    pub nonce: Vec<u8>,
    #[serde(with = "hex_bytes")]
    pub sealed: Vec<u8>,
    pub updated: i64,
}

/// What [`Vault::restore`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Restored {
    /// Logins added, or put back as a newer change in the backup has them.
    BroughtBack(u64),
    /// The device has logins in another vault, which was left as it is.
    OtherVault,
}

impl Sealed {
    /// The same bytes while the vault hasn't changed.
    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("plain structs")
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Sealed> {
        let s: Sealed = serde_json::from_slice(bytes)
            .map_err(|e| Error::Invalid(format!("the backup of your passwords can't be read: {e}")))?;
        if s.format != FORMAT || s.version != VERSION {
            return Err(Error::Invalid(format!(
                "the backup of your passwords is {} version {}, which this build can't read",
                s.format, s.version
            )));
        }
        let key_ok = |k: &Key| k.nonce.len() == 24 && !k.salt.is_empty();
        let passphrase = s.keys.iter().any(|k| k.kind == crate::store::PASSPHRASE);
        if !passphrase || !s.keys.iter().all(key_ok) || s.entries.iter().any(|e| e.nonce.len() != 24) {
            return Err(Error::Invalid("the backup of your passwords is damaged".into()));
        }
        Ok(s)
    }
}

/// The vault in file `path`, sealed, for a backup; `None` if there isn't one yet.
pub fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    if !path.exists() {
        return Ok(None);
    }
    let mut conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    Ok(sealed(&mut conn)?.map(|s| s.to_bytes()))
}

/// All of it as of one moment.
fn sealed(conn: &mut Connection) -> Result<Option<Sealed>> {
    let tx = conn.transaction()?;
    let keys = tx
        .prepare("SELECT kind, kdf, salt, nonce, sealed, updated FROM keys ORDER BY kind")?
        .query_map([], |r| {
            Ok(Key {
                kind: r.get(0)?,
                kdf: r.get(1)?,
                salt: r.get(2)?,
                nonce: r.get(3)?,
                sealed: r.get(4)?,
                updated: r.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if keys.is_empty() {
        return Ok(None);
    }
    let vault = tx.query_row("SELECT value FROM about WHERE key = 'vault'", [], |r| r.get(0))?;
    let entries = tx
        .prepare("SELECT id, nonce, sealed, updated FROM entries ORDER BY id")?
        .query_map([], |r| {
            Ok(Entry { id: r.get(0)?, nonce: r.get(1)?, sealed: r.get(2)?, updated: r.get(3)? })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Some(Sealed { format: FORMAT.into(), version: VERSION, vault, keys, entries }))
}

/// Read a backed-up vault from file `path`.
pub fn from_file(path: &Path) -> Result<Sealed> {
    let io = |e: std::io::Error| Error::Internal(format!("{}: {e}", path.display()));
    if std::fs::metadata(path).map_err(io)?.len() > MAX_BYTES {
        return Err(Error::Invalid("the backup of your passwords is too big".into()));
    }
    Sealed::from_bytes(&std::fs::read(path).map_err(io)?)
}

impl Vault {
    /// Bring back the vault in a backup. On a device with no logins it becomes the
    /// vault, locked, with the passphrase it had. In the same vault, logins the device
    /// hasn't are added, and the newer of two changes to one stays; its passphrase
    /// stays too. Another vault's logins are never mixed in or replaced.
    pub fn restore(&mut self, from: &Sealed) -> Result<Restored> {
        let tx = self.conn.transaction()?;
        let ours: Option<String> =
            tx.query_row("SELECT value FROM about WHERE key = 'vault'", [], |r| r.get(0)).optional()?;
        let set_up: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM keys)", [], |r| r.get(0))?;
        let same = set_up && ours.as_ref() == Some(&from.vault);
        if !same {
            if tx.query_row("SELECT EXISTS (SELECT 1 FROM entries)", [], |r| r.get(0))? {
                return Ok(Restored::OtherVault);
            }
            tx.execute("DELETE FROM keys", [])?;
            tx.execute("INSERT OR REPLACE INTO about (key, value) VALUES ('vault', ?1)", [&from.vault])?;
            for k in &from.keys {
                tx.execute(
                    "INSERT INTO keys (kind, kdf, salt, nonce, sealed, updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![k.kind, k.kdf, k.salt, k.nonce, k.sealed, k.updated],
                )?;
            }
        }
        let mut brought_back = 0;
        for e in &from.entries {
            brought_back += tx.execute(
                "INSERT INTO entries (id, nonce, sealed, updated) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (id) DO UPDATE SET nonce = excluded.nonce, sealed = excluded.sealed,
                    updated = excluded.updated WHERE excluded.updated > entries.updated",
                params![e.id, e.nonce, e.sealed, e.updated],
            )? as u64;
        }
        tx.commit()?;
        if !same {
            // Unlocked with the empty vault's key, which opens none of these.
            self.lock();
        }
        Ok(Restored::BroughtBack(brought_back))
    }

    /// Give a vault made before ids one.
    pub(crate) fn ensure_id(&self) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO about (key, value) VALUES ('vault', ?1)",
            [crate::store::hex(&random(16)?)],
        )?;
        Ok(())
    }
}

mod hex_bytes {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&crate::store::hex(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(d)?;
        let digits: Option<Vec<u8>> = text.chars().map(|c| c.to_digit(16).map(|d| d as u8)).collect();
        match digits {
            Some(d) if d.len() % 2 == 0 => Ok(d.chunks(2).map(|p| p[0] << 4 | p[1]).collect()),
            _ => Err(D::Error::custom("not bytes in hex")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Kdf;
    use protocol::passwords::SavedLogin;

    fn login(id: &str, password: &str) -> SavedLogin {
        SavedLogin {
            id: id.into(),
            title: id.into(),
            origins: vec!["https://example.com".into()],
            username: "josh".into(),
            password: password.into(),
            notes: String::new(),
            otp: None,
            created: 1,
            modified: 1,
            last_used: None,
        }
    }

    fn vault(passphrase: &str) -> Vault {
        let mut v = Vault::open_in_memory(Kdf::TEST).unwrap();
        v.setup(passphrase).unwrap();
        v
    }

    /// What a backup holds, through its bytes.
    fn backed_up(v: &mut Vault) -> Sealed {
        Sealed::from_bytes(&sealed(&mut v.conn).unwrap().unwrap().to_bytes()).unwrap()
    }

    fn set_updated(v: &Vault, id: &str, at: i64) {
        v.conn.execute("UPDATE entries SET updated = ?2 WHERE id = ?1", params![id, at]).unwrap();
    }

    #[test]
    fn a_fresh_device_gets_the_vault_back_locked() {
        let mut old = vault("correct horse");
        old.save(&login("a", "hunter2")).unwrap();
        let backup = backed_up(&mut old);
        assert!(!String::from_utf8(backup.to_bytes()).unwrap().contains("example.com"), "sealed");
        assert_eq!(backed_up(&mut old).to_bytes(), backup.to_bytes(), "unchanged, the same bytes");

        let mut new = Vault::open_in_memory(Kdf::TEST).unwrap();
        assert_eq!(sealed(&mut new.conn).unwrap(), None, "no vault to back up yet");
        assert_eq!(new.restore(&backup).unwrap(), Restored::BroughtBack(1));
        assert!(new.is_set_up().unwrap() && new.is_locked());
        assert!(matches!(new.unlock("wrong horse"), Err(Error::WrongPassphrase)));
        new.unlock("correct horse").unwrap();
        assert_eq!(new.get("a").unwrap().password, "hunter2");
        // It's the same vault now: restoring again changes nothing, and leaves it open.
        assert_eq!(new.restore(&backup).unwrap(), Restored::BroughtBack(0));
        assert!(!new.is_locked());
    }

    #[test]
    fn in_the_same_vault_missing_logins_come_back_and_newer_ones_stay() {
        let mut v = vault("correct horse");
        for (id, password) in [("deleted", "d"), ("changed", "old"), ("behind", "new")] {
            v.save(&login(id, password)).unwrap();
            set_updated(&v, id, 100);
        }
        let backup = backed_up(&mut v);
        v.delete("deleted").unwrap();
        v.save(&login("changed", "newer")).unwrap();
        v.save(&login("behind", "older")).unwrap();
        set_updated(&v, "behind", 50);
        v.save(&login("made since", "m")).unwrap();
        v.change_passphrase("correct horse", "battery staple").unwrap();
        assert_eq!(v.restore(&backup).unwrap(), Restored::BroughtBack(2));
        v.lock();
        v.unlock("battery staple").unwrap();
        let password = |id: &str| v.get(id).unwrap().password;
        assert_eq!(
            [password("deleted"), password("changed"), password("behind"), password("made since")],
            ["d", "newer", "new", "m"]
        );
    }

    #[test]
    fn the_recovery_code_comes_with_the_vault() {
        let code = backup_crypto::RecoveryCode::generate();
        let mut old = Vault::open_in_memory(Kdf::TEST).unwrap();
        old.set_reset_key(&code.reset_key()).unwrap();
        old.setup("correct horse").unwrap();
        old.save(&login("a", "hunter2")).unwrap();
        let mut new = Vault::open_in_memory(Kdf::TEST).unwrap();
        new.restore(&backed_up(&mut old)).unwrap();
        assert!(new.can_reset().unwrap());
        new.reset_passphrase(&code.words().join(" "), "battery staple").unwrap();
        assert_eq!(new.get("a").unwrap().password, "hunter2");
    }

    #[test]
    fn another_vaults_logins_are_left_alone() {
        let mut old = vault("correct horse");
        old.save(&login("a", "hunter2")).unwrap();
        let backup = backed_up(&mut old);
        let mut other = vault("battery staple");
        other.save(&login("b", "mine")).unwrap();
        let before = backed_up(&mut other);
        assert_eq!(other.restore(&backup).unwrap(), Restored::OtherVault);
        assert_eq!(backed_up(&mut other), before);
        // With none in it, it's replaced, and its key forgotten.
        other.delete("b").unwrap();
        assert_eq!(other.restore(&backup).unwrap(), Restored::BroughtBack(1));
        assert!(other.is_locked());
        other.unlock("correct horse").unwrap();
        assert_eq!(other.get("a").unwrap().password, "hunter2");
    }

    #[test]
    fn damaged_backups_are_refused() {
        let mut v = vault("correct horse");
        let good = backed_up(&mut v);
        assert!(Sealed::from_bytes(b"{").is_err());
        assert!(Sealed::from_bytes(&Sealed { version: 2, ..good.clone() }.to_bytes()).is_err());
        assert!(Sealed::from_bytes(&Sealed { keys: vec![], ..good }.to_bytes()).is_err());
    }
}
