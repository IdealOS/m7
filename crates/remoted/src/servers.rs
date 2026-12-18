//! The servers remoted may connect to, with the host keys agreed to, kept in
//! a JSON file in its state folder.

use std::path::{Path, PathBuf};

use protocol::remote::{AddRemoteServerParams, DEFAULT_PORT, MAX_SERVERS, RemoteServer};

use crate::ssh::{self, Failure};

pub struct Servers {
    path: Option<PathBuf>,
    list: Vec<RemoteServer>,
}

impl Servers {
    /// The servers in `path`, or none if it's missing or unreadable.
    pub fn load(path: &Path) -> Servers {
        let list = match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                log::warn!("remoted: ignoring {}: {e}", path.display());
                Vec::new()
            }),
            Err(_) => Vec::new(),
        };
        Servers { path: Some(path.to_owned()), list }
    }

    /// Servers kept only in memory, for tests.
    pub fn in_memory() -> Servers {
        Servers { path: None, list: Vec::new() }
    }

    pub fn list(&self) -> &[RemoteServer] {
        &self.list
    }

    pub fn get(&self, id: &str) -> Option<&RemoteServer> {
        self.list.iter().find(|s| s.id == id)
    }

    /// Keep a server. One with the same user, host and port is replaced
    /// (keeping its id), so adding a server again takes its new host key.
    pub fn add(&mut self, p: AddRemoteServerParams) -> Result<RemoteServer, Failure> {
        let bad = |m: &str| Failure::new(protocol::bus::code::BAD_REQUEST, m);
        let host = p.host.trim().to_owned();
        let user = p.user.trim().to_owned();
        if host.is_empty() || host.contains(char::is_whitespace) || host.starts_with('-') {
            return Err(bad("a server needs a host name"));
        }
        if user.is_empty() || user.contains(char::is_whitespace) {
            return Err(bad("a server needs a user name"));
        }
        let port = p.port.unwrap_or(DEFAULT_PORT);
        if port == 0 {
            return Err(bad("port 0 isn't a port"));
        }
        let key = ssh::parse_key(&p.host_key)?;
        let name =
            p.name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty()).unwrap_or_else(|| host.clone());
        let same = self.list.iter().position(|s| s.host == host && s.port == port && s.user == user);
        if same.is_none() && self.list.len() >= MAX_SERVERS {
            return Err(Failure::new(
                protocol::remote::code::TOO_MANY,
                format!("at most {MAX_SERVERS} servers"),
            ));
        }
        let id = same.map(|i| self.list[i].id.clone()).unwrap_or_else(new_id);
        let server = RemoteServer {
            id,
            name,
            host,
            port,
            user,
            host_key: ssh::openssh(&key),
            fingerprint: ssh::fingerprint(&key),
        };
        match same {
            Some(i) => self.list[i] = server.clone(),
            None => self.list.push(server.clone()),
        }
        self.save();
        Ok(server)
    }

    /// Forget a server; whether it was there.
    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.list.len();
        self.list.retain(|s| s.id != id);
        let removed = self.list.len() != before;
        if removed {
            self.save();
        }
        removed
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        let tmp = path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(&self.list).unwrap_or_default();
        if let Err(e) = std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, path)) {
            log::warn!("remoted: couldn't keep the servers in {}: {e}", path.display());
        }
    }
}

/// A new server id: 8 random bytes, in hex.
fn new_id() -> String {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).expect("random bytes");
    hex::encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host_key() -> String {
        use russh::keys::PrivateKey;
        use russh::keys::ssh_key::private::Ed25519Keypair;
        PrivateKey::from(Ed25519Keypair::from_seed(&[7; 32])).public_key().to_openssh().unwrap()
    }

    fn params(host: &str, user: &str) -> AddRemoteServerParams {
        AddRemoteServerParams {
            name: None,
            host: host.into(),
            port: None,
            user: user.into(),
            host_key: host_key(),
        }
    }

    #[test]
    fn adding_a_server_again_keeps_its_id_and_takes_the_new_key() {
        let dir = std::env::temp_dir().join(format!("remoted-servers-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("servers.json");
        let _ = std::fs::remove_file(&path);
        let mut s = Servers::load(&path);
        let a = s.add(params("box.local", "josh")).unwrap();
        assert_eq!((a.name.as_str(), a.port), ("box.local", 22));
        assert!(a.fingerprint.starts_with("SHA256:"), "{}", a.fingerprint);
        let again =
            s.add(AddRemoteServerParams { name: Some("Box".into()), ..params("box.local", "josh") }).unwrap();
        assert_eq!(again.id, a.id);
        assert_eq!(s.list().len(), 1);
        let other = s.add(params("box.local", "root")).unwrap();
        assert_ne!(other.id, a.id);

        // Kept on disk.
        let loaded = Servers::load(&path);
        assert_eq!(loaded.list().iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Box", "box.local"]);
        assert!(s.remove(&a.id));
        assert!(!s.remove(&a.id));
        assert_eq!(Servers::load(&path).list().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bad_servers_are_refused() {
        let mut s = Servers::in_memory();
        assert!(s.add(params("", "josh")).is_err());
        assert!(s.add(params("-oProxyCommand=x", "josh")).is_err());
        assert!(s.add(params("box", "")).is_err());
        assert!(
            s.add(AddRemoteServerParams { host_key: "not a key".into(), ..params("box", "josh") }).is_err()
        );
        assert!(s.add(AddRemoteServerParams { port: Some(0), ..params("box", "josh") }).is_err());
    }
}
