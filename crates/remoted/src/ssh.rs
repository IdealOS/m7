//! SSH and SFTP: connecting to a server whose host key is known, and the few
//! file operations remoted needs.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use protocol::remote::{MAX_ENTRIES, MAX_FILE_BYTES, RemoteEntry, RemoteServer, code};
use russh::client;
use russh::keys::{HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh_sftp::client::SftpSession;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{OpenFlags, StatusCode};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// How long connecting (and logging in) may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// How long one SFTP request may take.
const REQUEST_TIMEOUT_SECS: u64 = 30;

/// What went wrong, as a bus error code and a message for people.
#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    pub code: &'static str,
    pub message: String,
}

impl Failure {
    pub fn new(code: &'static str, message: impl Into<String>) -> Failure {
        Failure { code, message: message.into() }
    }

    /// Whether the server couldn't be reached at all, so trying again later
    /// may work.
    pub fn is_offline(&self) -> bool {
        self.code == code::UNREACHABLE
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// A key's SHA-256 fingerprint, as `ssh-keygen -l` shows it.
pub fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

/// A host key in OpenSSH form, without a comment.
pub fn openssh(key: &PublicKey) -> String {
    let mut key = key.clone();
    key.set_comment("");
    key.to_openssh().unwrap_or_default()
}

/// Parse a host key in OpenSSH form.
pub fn parse_key(text: &str) -> Result<PublicKey, Failure> {
    PublicKey::from_openssh(text.trim())
        .map_err(|e| Failure::new(protocol::bus::code::BAD_REQUEST, format!("not an SSH public key: {e}")))
}

/// Checks the server's host key: against the one agreed to, or (probing)
/// just keeps it.
struct Checker {
    expected: Option<PublicKey>,
    seen: Arc<Mutex<Option<PublicKey>>>,
}

impl client::Handler for Checker {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let key = match key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            PublicKeyOrCertificate::Certificate(c) => PublicKey::from(c.public_key().clone()),
        };
        let ok = self.expected.as_ref().is_some_and(|e| e.key_data() == key.key_data());
        *self.seen.lock().unwrap() = Some(key);
        Ok(ok)
    }
}

fn config() -> Arc<client::Config> {
    Arc::new(client::Config {
        inactivity_timeout: Some(Duration::from_secs(600)),
        keepalive_interval: Some(Duration::from_secs(30)),
        keepalive_max: 3,
        nodelay: true,
        ..Default::default()
    })
}

async fn tcp(host: &str, port: u16) -> Result<tokio::net::TcpStream, Failure> {
    let connect = tokio::net::TcpStream::connect((host, port));
    match tokio::time::timeout(CONNECT_TIMEOUT, connect).await {
        Ok(Ok(s)) => Ok(s),
        Ok(Err(e)) => Err(Failure::new(code::UNREACHABLE, format!("couldn't reach {host}:{port}: {e}"))),
        Err(_) => Err(Failure::new(code::UNREACHABLE, format!("{host}:{port} didn't answer"))),
    }
}

/// Connect to `host` only to learn its host key.
pub async fn probe(host: &str, port: u16) -> Result<PublicKey, Failure> {
    let stream = tcp(host, port).await?;
    let seen = Arc::new(Mutex::new(None));
    let checker = Checker { expected: None, seen: seen.clone() };
    // The checker refuses every key, so this always ends in an error; the key
    // it saw is the answer.
    let result =
        tokio::time::timeout(CONNECT_TIMEOUT, client::connect_stream(config(), stream, checker)).await;
    let key = seen.lock().unwrap().take();
    match (key, result) {
        (Some(key), _) => Ok(key),
        (None, Err(_)) => Err(Failure::new(code::UNREACHABLE, format!("{host}:{port} didn't answer"))),
        (None, Ok(Err(e))) => {
            Err(Failure::new(code::UNREACHABLE, format!("{host}:{port} doesn't speak SSH as expected: {e}")))
        }
        (None, Ok(Ok(_))) => Err(Failure::new(code::UNREACHABLE, "the server showed no host key")),
    }
}

/// A logged-in connection with an SFTP session on it.
pub struct Conn {
    handle: client::Handle<Checker>,
    sftp: SftpSession,
}

impl Conn {
    /// Connect to `server` as its user with `key`, refusing any host key but
    /// the one agreed to.
    pub async fn open(server: &RemoteServer, key: Arc<PrivateKey>) -> Result<Conn, Failure> {
        let expected = parse_key(&server.host_key)?;
        let stream = tcp(&server.host, server.port).await?;
        let seen = Arc::new(Mutex::new(None));
        let checker = Checker { expected: Some(expected.clone()), seen: seen.clone() };
        let name = format!("{}:{}", server.host, server.port);
        let connected = tokio::time::timeout(CONNECT_TIMEOUT, async {
            let mut handle = match client::connect_stream(config(), stream, checker).await {
                Ok(h) => h,
                Err(e) => {
                    let shown = seen.lock().unwrap().take();
                    return Err(match shown {
                        Some(k) if k.key_data() != expected.key_data() => Failure::new(
                            code::HOST_KEY_CHANGED,
                            format!(
                                "{name}'s host key is now {}, not the {} you agreed to",
                                fingerprint(&k),
                                fingerprint(&expected)
                            ),
                        ),
                        _ => Failure::new(code::UNREACHABLE, format!("couldn't connect to {name}: {e}")),
                    });
                }
            };
            let auth = handle
                .authenticate_publickey(&server.user, PrivateKeyWithHashAlg::new(key, None))
                .await
                .map_err(|e| Failure::new(code::UNREACHABLE, format!("couldn't log in to {name}: {e}")))?;
            if !auth.success() {
                return Err(Failure::new(
                    code::AUTH_FAILED,
                    format!(
                        "{name} refused this device's key for {}: add it to ~/.ssh/authorized_keys",
                        server.user
                    ),
                ));
            }
            let channel = handle
                .channel_open_session()
                .await
                .map_err(|e| Failure::new(code::UNREACHABLE, format!("{name}: {e}")))?;
            channel
                .request_subsystem(true, "sftp")
                .await
                .map_err(|e| Failure::new(code::UNREACHABLE, format!("{name} has no SFTP: {e}")))?;
            let sftp = SftpSession::new(channel.into_stream())
                .await
                .map_err(|e| Failure::new(code::UNREACHABLE, format!("{name} has no SFTP: {e}")))?;
            sftp.set_timeout(REQUEST_TIMEOUT_SECS);
            Ok(Conn { handle, sftp })
        })
        .await;
        connected.unwrap_or_else(|_| Err(Failure::new(code::UNREACHABLE, format!("{name} didn't answer"))))
    }

    /// Whether the connection has closed (the server went away).
    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }

    /// `path`'s full form: relative paths are from the user's home folder.
    pub async fn full_path(&self, path: &str) -> Result<String, Failure> {
        let path = if path.is_empty() { "." } else { path };
        self.sftp.canonicalize(path).await.map_err(|e| sftp_failure(path, e))
    }

    /// A folder's entries, folders first, then by name.
    pub async fn list(&self, path: &str) -> Result<Vec<RemoteEntry>, Failure> {
        let dir = self.sftp.read_dir(path).await.map_err(|e| sftp_failure(path, e))?;
        let mut entries = Vec::new();
        for e in dir {
            let name = e.file_name();
            if name == "." || name == ".." {
                continue;
            }
            let meta = e.metadata();
            let mut dir = meta.is_dir();
            if meta.is_symlink() {
                let target = format!("{}/{name}", path.trim_end_matches('/'));
                dir = self.sftp.metadata(target).await.is_ok_and(|m| m.is_dir());
            }
            entries.push(RemoteEntry {
                name,
                dir,
                size: meta.size.unwrap_or(0),
                mtime: meta.mtime.map_or(0, i64::from),
            });
            if entries.len() >= MAX_ENTRIES {
                break;
            }
        }
        entries.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.cmp(&b.name)));
        Ok(entries)
    }

    /// A text file's contents and modification time.
    pub async fn read(&self, path: &str) -> Result<(String, i64), Failure> {
        let meta = self.sftp.metadata(path).await.map_err(|e| sftp_failure(path, e))?;
        if meta.is_dir() {
            return Err(Failure::new(code::NO_SUCH_FILE, format!("{path} is a folder")));
        }
        if meta.size.unwrap_or(0) > MAX_FILE_BYTES {
            return Err(too_big(path));
        }
        let mut file = self.sftp.open(path).await.map_err(|e| sftp_failure(path, e))?;
        let mut bytes = Vec::new();
        // Read one byte past the cap, so a file that grew since `metadata` is
        // still caught.
        (&mut file)
            .take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|e| Failure::new(code::UNREACHABLE, format!("couldn't read {path}: {e}")))?;
        let _ = file.shutdown().await;
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(too_big(path));
        }
        let text = String::from_utf8(bytes)
            .map_err(|_| Failure::new(code::NOT_TEXT, format!("{path} isn't text")))?;
        Ok((text, meta.mtime.map_or(0, i64::from)))
    }

    /// Whether `path` exists.
    pub async fn exists(&self, path: &str) -> Result<bool, Failure> {
        self.sftp.try_exists(path).await.map_err(|e| sftp_failure(path, e))
    }

    /// Write `text` over `path` (making it if it's gone), and answer its new
    /// modification time.
    pub async fn write(&self, path: &str, text: &str) -> Result<i64, Failure> {
        let flags = OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE;
        let mut file = self.sftp.open_with_flags(path, flags).await.map_err(|e| sftp_failure(path, e))?;
        let wrote = async {
            file.write_all(text.as_bytes()).await?;
            file.flush().await?;
            file.shutdown().await
        };
        wrote.await.map_err(|e| Failure::new(code::UNREACHABLE, format!("couldn't write {path}: {e}")))?;
        let meta = self.sftp.metadata(path).await.map_err(|e| sftp_failure(path, e))?;
        Ok(meta.mtime.map_or(0, i64::from))
    }
}

fn too_big(path: &str) -> Failure {
    Failure::new(code::TOO_BIG, format!("{path} is larger than {} MB", MAX_FILE_BYTES / (1024 * 1024)))
}

fn sftp_failure(path: &str, e: SftpError) -> Failure {
    match e {
        SftpError::Status(s)
            if matches!(s.status_code, StatusCode::NoSuchFile | StatusCode::PermissionDenied) =>
        {
            let why = if s.status_code == StatusCode::NoSuchFile {
                "no such file or folder"
            } else {
                "not allowed"
            };
            Failure::new(code::NO_SUCH_FILE, format!("{path}: {why}"))
        }
        SftpError::Status(s) => Failure::new(code::NO_SUCH_FILE, format!("{path}: {}", s.error_message)),
        other => Failure::new(code::UNREACHABLE, format!("{path}: {other}")),
    }
}
