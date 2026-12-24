//! A small SSH server for the tests, in this process: it lets in one user with
//! one key (or any key in its home's `.ssh/authorized_keys`, or a password),
//! and serves SFTP from a folder on disk (its home). It can be
//! stopped and started again on the same port, to stand for a server going
//! away.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use russh::keys::ssh_key::private::Ed25519Keypair;
use russh::keys::{PrivateKey, PublicKey};
use russh::server::{Auth, ChannelOpenHandle, Msg, Session, VerifiedPublicKey};
use russh::{Channel, ChannelId};
use russh_sftp::protocol::{
    Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, SftpHandle, SftpString, Status, StatusCode,
};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

pub struct Sshd {
    pub port: u16,
    pub host_key: PrivateKey,
    home: PathBuf,
    user: String,
    authorized: Option<PublicKey>,
    password: Option<Password>,
    tasks: Arc<Mutex<Vec<JoinHandle<()>>>>,
}

/// A password the server takes, and how.
#[derive(Clone)]
pub struct Password {
    pub password: String,
    /// Only by keyboard-interactive login, as servers with
    /// `PasswordAuthentication no` but `KbdInteractiveAuthentication yes` do.
    pub keyboard_only: bool,
}

impl Sshd {
    /// Serve `home` to `user` logging in with `authorized`.
    pub async fn start(home: &Path, user: &str, authorized: PublicKey) -> Sshd {
        Sshd::start_with(home, user, Some(authorized), None).await
    }

    /// Serve `home` to `user` logging in with `authorized` (if any), a key in
    /// `home/.ssh/authorized_keys`, or `password` (if any).
    pub async fn start_with(
        home: &Path,
        user: &str,
        authorized: Option<PublicKey>,
        password: Option<Password>,
    ) -> Sshd {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut sshd = Sshd {
            port: listener.local_addr().unwrap().port(),
            host_key: PrivateKey::from(Ed25519Keypair::from_seed(&[42; 32])),
            home: std::fs::canonicalize(home).unwrap(),
            user: user.into(),
            authorized,
            password,
            tasks: Arc::new(Mutex::new(Vec::new())),
        };
        sshd.serve(listener);
        sshd
    }

    /// Stop listening and drop every connection.
    pub fn stop(&self) {
        for t in self.tasks.lock().unwrap().drain(..) {
            t.abort();
        }
    }

    /// Listen again on the same port.
    pub async fn restart(&mut self) {
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], self.port))).await.unwrap();
        self.serve(listener);
    }

    fn serve(&mut self, listener: TcpListener) {
        let config = Arc::new(russh::server::Config {
            keys: vec![self.host_key.clone()],
            auth_rejection_time: std::time::Duration::from_millis(10),
            auth_rejection_time_initial: Some(std::time::Duration::ZERO),
            ..Default::default()
        });
        let (home, user, authorized, password, tasks) = (
            self.home.clone(),
            self.user.clone(),
            self.authorized.clone(),
            self.password.clone(),
            self.tasks.clone(),
        );
        let accept = tokio::spawn(async move {
            loop {
                let Ok((socket, _)) = listener.accept().await else { return };
                let handler = SshSession {
                    home: home.clone(),
                    user: user.clone(),
                    authorized: authorized.clone(),
                    password: password.clone(),
                    channels: HashMap::new(),
                };
                let config = config.clone();
                let session = tokio::spawn(async move {
                    // Run the session in this task, so stopping drops it.
                    if let Ok((_handle, session)) = russh::server::start_stream(config, socket, handler).await
                    {
                        let _ = session.await;
                    }
                });
                tasks.lock().unwrap().push(session);
            }
        });
        self.tasks.lock().unwrap().push(accept);
    }
}

impl Drop for Sshd {
    fn drop(&mut self) {
        self.stop();
    }
}

struct SshSession {
    home: PathBuf,
    user: String,
    authorized: Option<PublicKey>,
    password: Option<Password>,
    channels: HashMap<ChannelId, Channel<Msg>>,
}

impl russh::server::Handler for SshSession {
    type Error = russh::Error;

    async fn auth_publickey(&mut self, user: &str, key: VerifiedPublicKey<'_>) -> Result<Auth, Self::Error> {
        let data = key.public_key.key_data();
        let listed = std::fs::read_to_string(self.home.join(".ssh/authorized_keys"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| PublicKey::from_openssh(l.trim()).ok())
            .any(|k| k.key_data() == data);
        let named = self.authorized.as_ref().is_some_and(|a| a.key_data() == data);
        Ok(if user == self.user && (named || listed) { Auth::Accept } else { Auth::reject() })
    }

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        let ok = self.password.as_ref().is_some_and(|p| !p.keyboard_only && p.password == password);
        Ok(if user == self.user && ok { Auth::Accept } else { Auth::reject() })
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        user: &str,
        _submethods: &str,
        response: Option<russh::server::Response<'a>>,
    ) -> Result<Auth, Self::Error> {
        let Some(p) = self.password.clone().filter(|_| user == self.user) else { return Ok(Auth::reject()) };
        Ok(match response {
            None => Auth::Partial {
                name: "".into(),
                instructions: "".into(),
                prompts: vec![("Password: ".into(), false)].into(),
            },
            Some(mut answers) => match answers.next() {
                Some(a) if a.as_ref() == p.password.as_bytes() => Auth::Accept,
                _ => Auth::reject(),
            },
        })
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn channel_eof(&mut self, channel: ChannelId, session: &mut Session) -> Result<(), Self::Error> {
        session.close(channel)?;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        channel_id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        match self.channels.remove(&channel_id) {
            Some(channel) if name == "sftp" => {
                session.channel_success(channel_id)?;
                let fs = Fs { home: self.home.clone(), open: HashMap::new(), next: 0 };
                russh_sftp::server::run(channel.into_stream(), fs).await;
            }
            _ => session.channel_failure(channel_id)?,
        }
        Ok(())
    }
}

enum Open {
    File(std::fs::File),
    Dir(Option<Vec<File>>),
}

/// SFTP on the real file system, with relative paths from `home`.
struct Fs {
    home: PathBuf,
    open: HashMap<Vec<u8>, Open>,
    next: u32,
}

fn ok(id: u32) -> Status {
    Status { id, status_code: StatusCode::Ok, error_message: "Ok".into(), language_tag: "en-US".into() }
}

fn io(e: std::io::Error) -> StatusCode {
    match e.kind() {
        std::io::ErrorKind::NotFound => StatusCode::NoSuchFile,
        std::io::ErrorKind::PermissionDenied => StatusCode::PermissionDenied,
        _ => StatusCode::Failure,
    }
}

impl Fs {
    fn path(&self, p: &SftpString) -> PathBuf {
        let p = Path::new(p.as_str());
        if p.is_absolute() { p.to_owned() } else { self.home.join(p) }
    }

    fn handle(&mut self, open: Open) -> SftpHandle {
        self.next += 1;
        let h = self.next.to_string().into_bytes();
        self.open.insert(h.clone(), open);
        SftpHandle::from(h)
    }
}

impl russh_sftp::server::Handler for Fs {
    type Error = StatusCode;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported
    }

    async fn realpath(&mut self, id: u32, path: SftpString) -> Result<Name, Self::Error> {
        let p = self.path(&path);
        let p = std::fs::canonicalize(&p).unwrap_or(p);
        Ok(Name { id, files: vec![File::dummy(p.to_string_lossy().into_owned())] })
    }

    async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, Self::Error> {
        let meta = std::fs::metadata(self.path(&path)).map_err(io)?;
        Ok(Attrs { id, attrs: FileAttributes::from(&meta) })
    }

    async fn lstat(&mut self, id: u32, path: SftpString) -> Result<Attrs, Self::Error> {
        let meta = std::fs::symlink_metadata(self.path(&path)).map_err(io)?;
        Ok(Attrs { id, attrs: FileAttributes::from(&meta) })
    }

    async fn open(
        &mut self,
        id: u32,
        filename: SftpString,
        pflags: OpenFlags,
        attrs: FileAttributes,
    ) -> Result<Handle, Self::Error> {
        use std::os::unix::fs::OpenOptionsExt;
        let file = std::fs::OpenOptions::new()
            .read(pflags.contains(OpenFlags::READ))
            .write(pflags.contains(OpenFlags::WRITE))
            .append(pflags.contains(OpenFlags::APPEND))
            .create(pflags.contains(OpenFlags::CREATE))
            .truncate(pflags.contains(OpenFlags::TRUNCATE))
            .mode(attrs.permissions.unwrap_or(0o644) & 0o777)
            .open(self.path(&filename))
            .map_err(io)?;
        Ok(Handle { id, handle: self.handle(Open::File(file)) })
    }

    async fn read(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        len: u32,
    ) -> Result<Data, Self::Error> {
        use std::io::{Read, Seek, SeekFrom};
        let Some(Open::File(f)) = self.open.get_mut(handle.as_bytes()) else {
            return Err(StatusCode::Failure);
        };
        f.seek(SeekFrom::Start(offset)).map_err(io)?;
        let mut data = vec![0; len as usize];
        let n = f.read(&mut data).map_err(io)?;
        if n == 0 {
            return Err(StatusCode::Eof);
        }
        data.truncate(n);
        Ok(Data { id, data })
    }

    async fn write(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<Status, Self::Error> {
        use std::io::{Seek, SeekFrom, Write};
        let Some(Open::File(f)) = self.open.get_mut(handle.as_bytes()) else {
            return Err(StatusCode::Failure);
        };
        f.seek(SeekFrom::Start(offset)).map_err(io)?;
        f.write_all(&data).map_err(io)?;
        Ok(ok(id))
    }

    async fn fstat(&mut self, id: u32, handle: SftpHandle) -> Result<Attrs, Self::Error> {
        let Some(Open::File(f)) = self.open.get(handle.as_bytes()) else { return Err(StatusCode::Failure) };
        Ok(Attrs { id, attrs: FileAttributes::from(&f.metadata().map_err(io)?) })
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> Result<Status, Self::Error> {
        self.open.remove(handle.as_bytes());
        Ok(ok(id))
    }

    async fn mkdir(
        &mut self,
        id: u32,
        path: SftpString,
        _attrs: FileAttributes,
    ) -> Result<Status, Self::Error> {
        std::fs::create_dir(self.path(&path)).map_err(io)?;
        Ok(ok(id))
    }

    async fn setstat(
        &mut self,
        id: u32,
        path: SftpString,
        attrs: FileAttributes,
    ) -> Result<Status, Self::Error> {
        use std::os::unix::fs::PermissionsExt;
        if let Some(mode) = attrs.permissions {
            std::fs::set_permissions(self.path(&path), std::fs::Permissions::from_mode(mode & 0o7777))
                .map_err(io)?;
        }
        Ok(ok(id))
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, Self::Error> {
        let mut files = Vec::new();
        for e in std::fs::read_dir(self.path(&path)).map_err(io)? {
            let e = e.map_err(io)?;
            let meta = e.metadata().map_err(io)?;
            files.push(File::new(e.file_name().to_string_lossy().into_owned(), FileAttributes::from(&meta)));
        }
        Ok(Handle { id, handle: self.handle(Open::Dir(Some(files))) })
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, Self::Error> {
        let Some(Open::Dir(files)) = self.open.get_mut(handle.as_bytes()) else {
            return Err(StatusCode::Failure);
        };
        match files.take() {
            Some(files) => Ok(Name { id, files }),
            None => Err(StatusCode::Eof),
        }
    }
}
