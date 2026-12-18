//! SSH and SFTP, through `remote-helper`: connecting to a server whose host key
//! is known, and the few file operations remoted needs.
//!
//! remoted never parses what a server sends. It opens the TCP connection and
//! hands it to a [`Helper`], a separate program in the tightest sandbox (its
//! own user, no new sockets, nowhere to write, capped memory), which speaks
//! SSH and SFTP over it ([`crate::helper`]) and answers over a Unix socket
//! ([`crate::wire`]). The device's private key stays here: remoted signs the
//! helper's one login, after checking it's a login as the server's user. A
//! password for [`Conn::sign_in`] goes to the helper for its one login and
//! is kept nowhere. And everything the helper answers is checked as a
//! stranger's words would be: files within [`MAX_FILE_BYTES`] and text,
//! listings bounded, codes known.

use std::cell::Cell;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::rc::Rc;
use std::time::Duration;

use protocol::remote::{MAX_FILE_BYTES, RemoteEntry, RemoteServer, code};
use russh::keys::ssh_encoding::Encode;
use russh::keys::{HashAlg, PrivateKey, PublicKey};
use tokio::net::UnixStream;

use crate::helper::CONNECT_TIMEOUT;
use crate::wire::{self, Answer, Request};

/// How long the helper gets to connect and log in, beyond its own limit.
const CONNECT_WAIT: Duration = Duration::from_secs(CONNECT_TIMEOUT.as_secs() + 5);

/// How long the helper gets to answer one request (a read or write of a file
/// of [`MAX_FILE_BYTES`] over a slow link among them).
const REQUEST_WAIT: Duration = Duration::from_secs(120);

/// The Unix user the helper runs as (when remoted is root): one nothing else
/// uses, which owns no files and can't log in.
pub const HELPER_USER: u32 = 61_014;

/// How much memory the helper may map: a file of [`MAX_FILE_BYTES`] a few
/// times over, and SSH's buffers.
pub const HELPER_MEMORY: u64 = 256 * 1024 * 1024;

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

pub(crate) fn too_big(path: &str) -> Failure {
    Failure::new(code::TOO_BIG, format!("{path} is larger than {} MB", MAX_FILE_BYTES / (1024 * 1024)))
}

/// How remoted starts `remote-helper`.
#[derive(Debug, Clone)]
pub struct Helper {
    pub program: PathBuf,
    /// Whether to sandbox it (not when `IDEALOS_NO_SANDBOX` is set, as in
    /// tests on a Mac).
    pub sandboxed: bool,
}

impl Helper {
    pub fn new(program: impl Into<PathBuf>, sandboxed: bool) -> Helper {
        Helper { program: program.into(), sandboxed }
    }

    /// `remote-helper` beside remoted's own program, sandboxed unless
    /// `IDEALOS_NO_SANDBOX` is set.
    pub fn beside_me() -> Helper {
        let program = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("remote-helper")))
            .unwrap_or_else(|| PathBuf::from("remote-helper"));
        Helper::new(program, std::env::var_os("IDEALOS_NO_SANDBOX").is_none())
    }

    /// Start a helper on `tcp`, answering on a socket of its own.
    fn start(&self, tcp: tokio::net::TcpStream) -> Result<Running, Failure> {
        let failed = |e: std::io::Error| {
            Failure::new(code::FAILED, format!("couldn't start {}: {e}", self.program.display()))
        };
        let tcp: OwnedFd = tcp.into_std().map_err(failed)?.into();
        let (ours, theirs) = std::os::unix::net::UnixStream::pair().map_err(failed)?;
        let mut cmd = tokio::process::Command::new(&self.program);
        cmd.stdin(Stdio::from(tcp))
            .stdout(Stdio::from(OwnedFd::from(theirs)))
            .stderr(Stdio::inherit())
            .current_dir("/")
            .env_clear()
            .kill_on_drop(true);
        if self.sandboxed {
            sandbox_it(&mut cmd, &self.program).map_err(failed)?;
        }
        let child = cmd.spawn().map_err(failed)?;
        ours.set_nonblocking(true).map_err(failed)?;
        let io = UnixStream::from_std(ours).map_err(failed)?;
        Ok(Running { _child: child, io: tokio::sync::Mutex::new(io), broken: Cell::new(false) })
    }
}

fn sandbox_it(cmd: &mut tokio::process::Command, program: &Path) -> std::io::Result<()> {
    use sandbox::{Limit, Sandbox, Spec};
    let limits = vec![
        (Limit::Memory, HELPER_MEMORY),
        (Limit::FileSize, 0),
        (Limit::OpenFiles, 32),
        (Limit::CoreSize, 0),
    ];
    let sb = Sandbox::prepare(&Spec::for_helper(program, HELPER_USER, limits))?;
    if !sb.limits_files() {
        log::warn!("remoted: this kernel has no Landlock, so the SSH helper may read any file its user can");
    }
    // SAFETY: enter only makes system calls, between fork and exec.
    unsafe { cmd.pre_exec(move || sb.enter()) };
    Ok(())
}

/// A helper at work, and the socket it answers on.
struct Running {
    /// Killed when dropped.
    _child: tokio::process::Child,
    io: tokio::sync::Mutex<UnixStream>,
    /// Whether it stopped making sense (or answering), so it's done with.
    broken: Cell<bool>,
}

impl Running {
    /// Send `request` (and `body`), and take its answer, checked, within
    /// `wait`. A helper that doesn't answer, or answers nonsense, is broken.
    async fn ask(
        &self,
        request: &Request,
        body: &[u8],
        wait: Duration,
    ) -> Result<(Answer, Vec<u8>), Failure> {
        if self.broken.get() {
            return Err(Failure::new(code::UNREACHABLE, "the connection has closed"));
        }
        let mut io = self.io.lock().await;
        let exchange = async {
            wire::send(&mut *io, request, body).await?;
            wire::recv::<_, Answer>(&mut *io).await
        };
        let answer = match tokio::time::timeout(wait, exchange).await {
            Ok(Ok(Some(a))) => a,
            Ok(Ok(None)) => return Err(self.broke("the connection has closed")),
            Ok(Err(e)) => return Err(self.broke(&format!("the SSH helper: {e}"))),
            Err(_) => return Err(self.broke("the server didn't answer in time")),
        };
        drop(io);
        self.checked(answer)
    }

    /// Take one more answer (after [`Answer::Sign`]).
    async fn reply(&self, request: &Request, body: &[u8]) -> Result<(Answer, Vec<u8>), Failure> {
        self.ask(request, body, CONNECT_WAIT).await
    }

    fn checked(&self, (answer, body): (Answer, Vec<u8>)) -> Result<(Answer, Vec<u8>), Failure> {
        match answer.checked() {
            Ok(Answer::Failed { code, message }) => Err(Failure::new(wire::known_code(&code), message)),
            Ok(a) => Ok((a, body)),
            Err(f) => {
                self.broken.set(true);
                Err(f)
            }
        }
    }

    fn broke(&self, why: &str) -> Failure {
        self.broken.set(true);
        Failure::new(code::UNREACHABLE, why)
    }
}

/// An answer the helper shouldn't have given.
fn unexpected(answer: &Answer) -> Failure {
    Failure::new(code::FAILED, format!("the SSH helper answered out of turn ({answer:?})"))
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
pub async fn probe(helper: &Helper, host: &str, port: u16) -> Result<PublicKey, Failure> {
    let running = helper.start(tcp(host, port).await?)?;
    let name = format!("{host}:{port}");
    match running.ask(&Request::Probe { name }, &[], CONNECT_WAIT).await? {
        (Answer::Probed { host_key }, _) => parse_key(&host_key)
            .map_err(|_| Failure::new(code::UNREACHABLE, "the server showed a host key that isn't one")),
        (other, _) => Err(unexpected(&other)),
    }
}

/// A logged-in connection with an SFTP session on it, in a helper.
pub struct Conn {
    helper: Rc<Running>,
}

impl Conn {
    /// Connect to `server` as its user with `key`, refusing any host key but
    /// the one agreed to.
    pub async fn open(helper: &Helper, server: &RemoteServer, key: &PrivateKey) -> Result<Conn, Failure> {
        parse_key(&server.host_key)?;
        let public = key.public_key();
        let blob = public.key_data().encode_vec().map_err(|e| Failure::new(code::FAILED, e.to_string()))?;
        let running = Rc::new(helper.start(tcp(&server.host, server.port).await?)?);
        let request = Request::Connect {
            name: format!("{}:{}", server.host, server.port),
            user: server.user.clone(),
            host_key: server.host_key.clone(),
            public_key: public.to_openssh().unwrap_or_default(),
        };
        let mut answer = running.ask(&request, &[], CONNECT_WAIT).await?;
        let mut signed = false;
        loop {
            answer = match answer {
                (Answer::Connected, _) => return Ok(Conn { helper: running }),
                // Sign one login, as this server's user with this key, and nothing else.
                (Answer::Sign, data) if !signed && wire::check_to_sign(&data, &server.user, &blob) => {
                    signed = true;
                    let signature = sign(key, &data)?;
                    running.reply(&Request::Signed { ok: true }, &signature).await?
                }
                (Answer::Sign, _) => {
                    log::warn!("remoted: the SSH helper for {} asked to sign something else", server.host);
                    running.broken.set(true);
                    return Err(Failure::new(
                        code::FAILED,
                        "the SSH helper asked to sign something it shouldn't",
                    ));
                }
                (other, _) => return Err(unexpected(&other)),
            };
        }
    }

    /// Connect to `server` as its user with their `password`, once, refusing
    /// any host key but the one agreed to; with `add_key` (the device's public
    /// key, one `authorized_keys` line), add it on the server. The connection,
    /// and whether the key was added.
    pub async fn sign_in(
        helper: &Helper,
        server: &RemoteServer,
        password: String,
        add_key: Option<String>,
    ) -> Result<(Conn, bool), Failure> {
        parse_key(&server.host_key)?;
        let running = Rc::new(helper.start(tcp(&server.host, server.port).await?)?);
        let request = Request::SignIn {
            name: format!("{}:{}", server.host, server.port),
            user: server.user.clone(),
            host_key: server.host_key.clone(),
            password: wire::Secret(password),
            add_key,
        };
        let answer = running.ask(&request, &[], CONNECT_WAIT).await;
        drop(request);
        match answer? {
            (Answer::SignedIn { key_added }, _) => Ok((Conn { helper: running }, key_added)),
            (other, _) => Err(unexpected(&other)),
        }
    }

    /// Whether the connection has closed (the server or the helper went away).
    pub fn is_closed(&self) -> bool {
        self.helper.broken.get()
    }

    async fn ask(&self, request: Request, body: &[u8]) -> Result<(Answer, Vec<u8>), Failure> {
        self.helper.ask(&request, body, REQUEST_WAIT).await
    }

    /// `path`'s full form: relative paths are from the user's home folder.
    pub async fn full_path(&self, path: &str) -> Result<String, Failure> {
        match self.ask(Request::FullPath { path: path.into() }, &[]).await? {
            (Answer::Path { path }, _) => Ok(path),
            (other, _) => Err(unexpected(&other)),
        }
    }

    /// A folder's entries, folders first, then by name.
    pub async fn list(&self, path: &str) -> Result<Vec<RemoteEntry>, Failure> {
        match self.ask(Request::List { path: path.into() }, &[]).await? {
            (Answer::Entries { mut entries }, _) => {
                entries.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.cmp(&b.name)));
                Ok(entries)
            }
            (other, _) => Err(unexpected(&other)),
        }
    }

    /// A text file's contents and modification time.
    pub async fn read(&self, path: &str) -> Result<(String, i64), Failure> {
        match self.ask(Request::Read { path: path.into() }, &[]).await? {
            (Answer::File { mtime }, bytes) => {
                if bytes.len() as u64 > MAX_FILE_BYTES {
                    return Err(too_big(path));
                }
                let text = String::from_utf8(bytes)
                    .map_err(|_| Failure::new(code::NOT_TEXT, format!("{path} isn't text")))?;
                Ok((text, mtime))
            }
            (other, _) => Err(unexpected(&other)),
        }
    }

    /// Whether `path` exists.
    pub async fn exists(&self, path: &str) -> Result<bool, Failure> {
        match self.ask(Request::Exists { path: path.into() }, &[]).await? {
            (Answer::Exists { exists }, _) => Ok(exists),
            (other, _) => Err(unexpected(&other)),
        }
    }

    /// Write `text` over `path` (making it if it's gone), and answer its new
    /// modification time.
    pub async fn write(&self, path: &str, text: &str) -> Result<i64, Failure> {
        if text.len() as u64 > MAX_FILE_BYTES {
            return Err(too_big(path));
        }
        match self.ask(Request::Write { path: path.into() }, text.as_bytes()).await? {
            (Answer::Wrote { mtime }, _) => Ok(mtime),
            (other, _) => Err(unexpected(&other)),
        }
    }
}

/// Sign `data` with `key`, as SSH encodes a signature (its algorithm, then
/// the signature).
fn sign(key: &PrivateKey, data: &[u8]) -> Result<Vec<u8>, Failure> {
    use russh::keys::signature::Signer;
    let signature: russh::keys::ssh_key::Signature =
        key.try_sign(data).map_err(|e| Failure::new(code::FAILED, format!("couldn't sign: {e}")))?;
    signature.encode_vec().map_err(|e| Failure::new(code::FAILED, format!("couldn't sign: {e}")))
}
