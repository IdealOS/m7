//! `remote-helper`'s side: SSH and SFTP on a connection remoted opened,
//! answering remoted's requests (see [`crate::wire`]).
//!
//! Everything a server sends is parsed here, in the helper's sandbox, never in
//! remoted. The helper holds no private key: it asks remoted to sign the one
//! login it makes ([`Remoted`]).

use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use protocol::remote::{MAX_ENTRIES, MAX_FILE_BYTES, RemoteEntry, code};
use russh::client;
use russh::keys::agent::AgentIdentity;
use russh::keys::{HashAlg, PublicKey, PublicKeyOrCertificate};
use russh_sftp::client::SftpSession;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{OpenFlags, StatusCode};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};

use crate::ssh::{Failure, fingerprint, parse_key};
use crate::wire::{self, Answer, Request};

/// How long connecting (and logging in) may take.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// How long one SFTP request may take.
const REQUEST_TIMEOUT_SECS: u64 = 30;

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

/// The control connection to remoted.
pub struct Remoted {
    read: OwnedReadHalf,
    write: OwnedWriteHalf,
    /// Whether the one login has been signed already.
    signed: bool,
}

impl Remoted {
    pub fn new(control: tokio::net::UnixStream) -> Remoted {
        let (read, write) = control.into_split();
        Remoted { read, write, signed: false }
    }

    async fn answer(&mut self, answer: &Answer, body: &[u8]) -> io::Result<()> {
        wire::send(&mut self.write, answer, body).await
    }

    async fn failed(&mut self, f: Failure) -> io::Result<()> {
        self.answer(&Answer::Failed { code: f.code.into(), message: f.message }, &[]).await
    }
}

#[derive(Debug)]
pub enum SignError {
    Send,
    Io(io::Error),
    Refused,
}

impl From<russh::SendError> for SignError {
    fn from(_: russh::SendError) -> SignError {
        SignError::Send
    }
}

impl std::fmt::Display for SignError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SignError::Send => f.write_str("the connection closed"),
            SignError::Io(e) => write!(f, "remoted: {e}"),
            SignError::Refused => f.write_str("remoted wouldn't sign the login"),
        }
    }
}

/// remoted signs for the helper: the data goes to remoted, and the signature
/// comes back, added to the data as SSH writes it (a `string`).
impl russh::Signer for Remoted {
    type Error = SignError;

    #[allow(clippy::manual_async_fn)]
    fn auth_sign(
        &mut self,
        _key: &AgentIdentity,
        _hash_alg: Option<HashAlg>,
        mut to_sign: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, SignError>> + Send {
        async move {
            if self.signed {
                return Err(SignError::Refused);
            }
            self.signed = true;
            self.answer(&Answer::Sign, &to_sign).await.map_err(SignError::Io)?;
            match wire::recv::<_, Request>(&mut self.read).await.map_err(SignError::Io)? {
                Some((Request::Signed { ok: true }, signature)) if !signature.is_empty() => {
                    to_sign.extend((signature.len() as u32).to_be_bytes());
                    to_sign.extend(signature);
                    Ok(to_sign)
                }
                _ => Err(SignError::Refused),
            }
        }
    }
}

/// Answer remoted on `control` about the server at the other end of `tcp`,
/// until remoted closes `control` (or the first request is a probe, which
/// ends it). Errors are the control connection's.
pub async fn run(tcp: TcpStream, control: tokio::net::UnixStream) -> io::Result<()> {
    let mut remoted = Remoted::new(control);
    let Some((first, _)) = wire::recv::<_, Request>(&mut remoted.read).await? else { return Ok(()) };
    match first {
        Request::Probe { name } => match probe(tcp, &name).await {
            Ok(key) => remoted.answer(&Answer::Probed { host_key: crate::ssh::openssh(&key) }, &[]).await,
            Err(f) => remoted.failed(f).await,
        },
        Request::Connect { name, user, host_key, public_key } => {
            let conn = match connect(tcp, &mut remoted, &name, &user, &host_key, &public_key).await {
                Ok(c) => c,
                Err(f) => return remoted.failed(f).await,
            };
            remoted.answer(&Answer::Connected, &[]).await?;
            serve(conn, remoted).await
        }
        _ => remoted.failed(Failure::new(code::FAILED, "the helper wasn't told what to connect to")).await,
    }
}

/// Learn the host key of the server at the other end of `tcp`.
async fn probe(tcp: TcpStream, name: &str) -> Result<PublicKey, Failure> {
    let seen = Arc::new(Mutex::new(None));
    let checker = Checker { expected: None, seen: seen.clone() };
    // The checker refuses every key, so this always ends in an error; the key
    // it saw is the answer.
    let result = tokio::time::timeout(CONNECT_TIMEOUT, client::connect_stream(config(), tcp, checker)).await;
    let key = seen.lock().unwrap().take();
    match (key, result) {
        (Some(key), _) => Ok(key),
        (None, Err(_)) => Err(Failure::new(code::UNREACHABLE, format!("{name} didn't answer"))),
        (None, Ok(Err(e))) => {
            Err(Failure::new(code::UNREACHABLE, format!("{name} doesn't speak SSH as expected: {e}")))
        }
        (None, Ok(Ok(_))) => Err(Failure::new(code::UNREACHABLE, "the server showed no host key")),
    }
}

/// A logged-in connection with an SFTP session on it.
struct Conn {
    _handle: client::Handle<Checker>,
    sftp: SftpSession,
}

async fn connect(
    tcp: TcpStream,
    remoted: &mut Remoted,
    name: &str,
    user: &str,
    host_key: &str,
    public_key: &str,
) -> Result<Conn, Failure> {
    let expected = parse_key(host_key)?;
    let public = parse_key(public_key)?;
    let seen = Arc::new(Mutex::new(None));
    let checker = Checker { expected: Some(expected.clone()), seen: seen.clone() };
    let connected = tokio::time::timeout(CONNECT_TIMEOUT, async {
        let mut handle = match client::connect_stream(config(), tcp, checker).await {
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
            .authenticate_publickey_with(user, public, None, remoted)
            .await
            .map_err(|e| Failure::new(code::UNREACHABLE, format!("couldn't log in to {name}: {e}")))?;
        if !auth.success() {
            return Err(Failure::new(
                code::AUTH_FAILED,
                format!("{name} refused this device's key for {user}: add it to ~/.ssh/authorized_keys"),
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
        Ok(Conn { _handle: handle, sftp })
    })
    .await;
    connected.unwrap_or_else(|_| Err(Failure::new(code::UNREACHABLE, format!("{name} didn't answer"))))
}

/// Answer file requests until remoted closes the control connection.
async fn serve(conn: Conn, mut remoted: Remoted) -> io::Result<()> {
    while let Some((request, body)) = wire::recv::<_, Request>(&mut remoted.read).await? {
        let answer = match request {
            Request::FullPath { path } => {
                conn.full_path(&path).await.map(|path| (Answer::Path { path }, None))
            }
            Request::List { path } => {
                conn.list(&path).await.map(|entries| (Answer::Entries { entries }, None))
            }
            Request::Read { path } => {
                conn.read(&path).await.map(|(b, mtime)| (Answer::File { mtime }, Some(b)))
            }
            Request::Exists { path } => {
                conn.exists(&path).await.map(|exists| (Answer::Exists { exists }, None))
            }
            Request::Write { path } => {
                conn.write(&path, &body).await.map(|mtime| (Answer::Wrote { mtime }, None))
            }
            _ => Err(Failure::new(code::FAILED, "the helper is connected already")),
        };
        match answer {
            Ok((a, body)) => remoted.answer(&a, body.as_deref().unwrap_or_default()).await?,
            Err(f) => remoted.failed(f).await?,
        }
    }
    Ok(())
}

impl Conn {
    /// `path`'s full form: relative paths are from the user's home folder.
    async fn full_path(&self, path: &str) -> Result<String, Failure> {
        let path = if path.is_empty() { "." } else { path };
        self.sftp.canonicalize(path).await.map_err(|e| sftp_failure(path, e))
    }

    /// A folder's entries, folders first, then by name.
    async fn list(&self, path: &str) -> Result<Vec<RemoteEntry>, Failure> {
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

    /// A file's bytes (at most one past the cap: remoted checks the cap and
    /// that it's text) and its modification time.
    async fn read(&self, path: &str) -> Result<(Vec<u8>, i64), Failure> {
        let meta = self.sftp.metadata(path).await.map_err(|e| sftp_failure(path, e))?;
        if meta.is_dir() {
            return Err(Failure::new(code::NO_SUCH_FILE, format!("{path} is a folder")));
        }
        if meta.size.unwrap_or(0) > MAX_FILE_BYTES {
            return Err(crate::ssh::too_big(path));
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
        Ok((bytes, meta.mtime.map_or(0, i64::from)))
    }

    /// Whether `path` exists.
    async fn exists(&self, path: &str) -> Result<bool, Failure> {
        self.sftp.try_exists(path).await.map_err(|e| sftp_failure(path, e))
    }

    /// Write `bytes` over `path` (making it if it's gone), and answer its new
    /// modification time.
    async fn write(&self, path: &str, bytes: &[u8]) -> Result<i64, Failure> {
        let flags = OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE;
        let mut file = self.sftp.open_with_flags(path, flags).await.map_err(|e| sftp_failure(path, e))?;
        let wrote = async {
            file.write_all(bytes).await?;
            file.flush().await?;
            file.shutdown().await
        };
        wrote.await.map_err(|e| Failure::new(code::UNREACHABLE, format!("couldn't write {path}: {e}")))?;
        let meta = self.sftp.metadata(path).await.map_err(|e| sftp_failure(path, e))?;
        Ok(meta.mtime.map_or(0, i64::from))
    }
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
