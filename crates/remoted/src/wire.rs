//! How remoted talks to `remote-helper`, the sandboxed program that speaks SSH
//! and SFTP for it.
//!
//! remoted opens the TCP connection to a server (the helper may make no
//! sockets) and starts a helper with it as standard input and one end of a
//! Unix socket pair as standard output. Over that socket they send frames:
//! a little-endian `u32` length and that much JSON (a [`Request`] or an
//! [`Answer`]), then a `u32` length and that many raw bytes (a file's text,
//! or the data to sign), which is empty for most messages.
//!
//! The helper never holds the device's private key. When the server asks it
//! to prove who it is, it sends remoted the data to sign ([`Answer::Sign`]);
//! remoted checks that it's a request to log in as the server's user with
//! the device's key ([`check_to_sign`]), signs it once, and sends back the
//! signature ([`Request::Signed`]).
//!
//! A server that doesn't take the device's key yet can be signed in to with
//! the user's password ([`Request::SignIn`]): that one login is the only time
//! the helper sees it, and it can add the device's public key to
//! `~/.ssh/authorized_keys` there, so the next login needs no password.
//!
//! remoted trusts nothing the helper says: [`Answer::checked`] bounds every
//! field, as for anything a stranger's server could have made up.

use std::io;

use protocol::remote::{MAX_ENTRIES, MAX_FILE_BYTES, RemoteEntry, code};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::ssh::Failure;

/// The longest JSON part of a frame (a listing of [`MAX_ENTRIES`] names fits).
pub const MAX_HEADER: u32 = 4 * 1024 * 1024;
/// The longest raw part: a file of [`MAX_FILE_BYTES`] and one byte over, so a
/// file that grew past the cap is still seen to.
pub const MAX_BODY: u32 = MAX_FILE_BYTES as u32 + 1;
/// The longest name in a listing, in bytes (as most file systems allow).
pub const MAX_NAME: usize = 255;
/// The longest path the helper may answer with, in bytes.
pub const MAX_PATH: usize = 4096;
/// The longest message about what went wrong, in characters.
pub const MAX_MESSAGE: usize = 300;

/// What remoted asks the helper.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    /// Learn the server's host key, and stop.
    Probe {
        name: String,
    },
    /// Log in as `user` with the device's key (`public_key`, OpenSSH form),
    /// refusing any host key but `host_key`, and start SFTP.
    Connect {
        name: String,
        user: String,
        host_key: String,
        public_key: String,
    },
    /// Log in as `user` with `password` (password, else keyboard-interactive
    /// login), refusing any host key but `host_key`, and start SFTP; then, with
    /// `add_key`, add that line to `~/.ssh/authorized_keys` if it isn't there.
    SignIn {
        name: String,
        user: String,
        host_key: String,
        password: Secret,
        add_key: Option<String>,
    },
    /// The signature asked for, as the body; or `ok: false` when remoted
    /// won't sign.
    Signed {
        ok: bool,
    },
    FullPath {
        path: String,
    },
    List {
        path: String,
    },
    Read {
        path: String,
    },
    Exists {
        path: String,
    },
    /// Write the body over `path`.
    Write {
        path: String,
    },
}

/// What the helper answers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Answer {
    /// Sign the body, to log in.
    Sign,
    /// The server's host key, in OpenSSH form.
    Probed {
        host_key: String,
    },
    /// Logged in, with SFTP.
    Connected,
    /// Logged in with the password, with SFTP; whether the key was added.
    SignedIn {
        key_added: bool,
    },
    Path {
        path: String,
    },
    Entries {
        entries: Vec<RemoteEntry>,
    },
    /// A file's modification time; its bytes are the body.
    File {
        mtime: i64,
    },
    Exists {
        exists: bool,
    },
    /// Written; the file's new modification time.
    Wrote {
        mtime: i64,
    },
    Failed {
        code: String,
        message: String,
    },
}

/// A password: sent as is, but never shown by `Debug`, so it can't end up
/// in a log.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(…)")
    }
}

/// The codes the helper may fail with.
const CODES: [&str; 7] = [
    code::UNREACHABLE,
    code::HOST_KEY_CHANGED,
    code::AUTH_FAILED,
    code::NO_SUCH_FILE,
    code::NOT_TEXT,
    code::TOO_BIG,
    code::FAILED,
];

/// `code` if the helper may fail with it, else [`code::FAILED`].
pub fn known_code(code: &str) -> &'static str {
    CODES.into_iter().find(|c| *c == code).unwrap_or(code::FAILED)
}

/// `s` without control characters, cut to `max` characters.
fn clean(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(max).collect()
}

impl Answer {
    /// The answer as remoted may use it: a failure's code one remoted knows
    /// and its message short and printable; a listing within
    /// [`MAX_ENTRIES`], of names that are names; a path that's a full path.
    /// Anything it can't make sense of is an error.
    pub fn checked(self) -> Result<Answer, Failure> {
        let bad = |what: &str| Failure::new(code::FAILED, format!("the SSH helper answered with {what}"));
        Ok(match self {
            Answer::Failed { code, message } => {
                Answer::Failed { code: known_code(&code).into(), message: clean(&message, MAX_MESSAGE) }
            }
            Answer::Path { path } => {
                if !path.starts_with('/') || path.len() > MAX_PATH || path.chars().any(char::is_control) {
                    return Err(bad("a path that isn't one"));
                }
                Answer::Path { path }
            }
            Answer::Entries { entries } => {
                if entries.len() > MAX_ENTRIES {
                    return Err(bad("too long a listing"));
                }
                let entries = entries
                    .into_iter()
                    .filter(|e| {
                        !e.name.is_empty()
                            && e.name.len() <= MAX_NAME
                            && e.name != "."
                            && e.name != ".."
                            && !e.name.contains('/')
                            && !e.name.chars().any(char::is_control)
                    })
                    .map(|e| RemoteEntry { size: e.size.min(u64::MAX >> 1), ..e })
                    .collect();
                Answer::Entries { entries }
            }
            Answer::Probed { host_key } => {
                if host_key.len() > 16 * 1024 {
                    return Err(bad("too long a host key"));
                }
                Answer::Probed { host_key }
            }
            other => other,
        })
    }
}

/// Write one frame: `header` as JSON, then `body`.
pub async fn send<W, T>(w: &mut W, header: &T, body: &[u8]) -> io::Result<()>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let json = serde_json::to_vec(header).map_err(io::Error::other)?;
    if json.len() > MAX_HEADER as usize || body.len() > MAX_BODY as usize {
        return Err(io::Error::other("a frame too big to send"));
    }
    let mut frame = Vec::with_capacity(8 + json.len() + body.len());
    frame.extend((json.len() as u32).to_le_bytes());
    frame.extend(&json);
    frame.extend((body.len() as u32).to_le_bytes());
    frame.extend(body);
    w.write_all(&frame).await?;
    w.flush().await
}

/// Read one frame: its header, as `T`, and its body. None when the other end
/// has closed between frames.
pub async fn recv<R, T>(r: &mut R) -> io::Result<Option<(T, Vec<u8>)>>
where
    R: AsyncRead + Unpin,
    T: for<'de> Deserialize<'de>,
{
    let mut len = [0u8; 4];
    match r.read_exact(&mut len).await {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let n = u32::from_le_bytes(len);
    if n > MAX_HEADER {
        return Err(io::Error::other("a frame's header is too long"));
    }
    let mut json = vec![0u8; n as usize];
    r.read_exact(&mut json).await?;
    let header = serde_json::from_slice(&json).map_err(io::Error::other)?;
    r.read_exact(&mut len).await?;
    let n = u32::from_le_bytes(len);
    if n > MAX_BODY {
        return Err(io::Error::other("a frame's body is too long"));
    }
    let mut body = vec![0u8; n as usize];
    r.read_exact(&mut body).await?;
    Ok(Some((header, body)))
}

/// SSH's `SSH_MSG_USERAUTH_REQUEST`.
const USERAUTH_REQUEST: u8 = 50;

/// Read an SSH `string` (a big-endian `u32` length, then that many bytes).
fn string<'a>(data: &mut &'a [u8]) -> Option<&'a [u8]> {
    let (len, rest) = data.split_first_chunk::<4>()?;
    let len = u32::from_be_bytes(*len) as usize;
    let (s, rest) = (rest.get(..len)?, rest.get(len..)?);
    *data = rest;
    Some(s)
}

/// Whether `data` is what a client signs to log in to a server as `user` with
/// public key `key` (its SSH encoding), as RFC 4252 §7 lays it out: the
/// session id, then a `publickey` request for the `ssh-connection` service
/// with that key. Nothing else is signed, so a helper that went wrong can't
/// have the device's key sign anything else, or log in as anyone else.
pub fn check_to_sign(data: &[u8], user: &str, key: &[u8]) -> bool {
    let mut d = data;
    let parts = (|| {
        let session = string(&mut d)?;
        let (&kind, rest) = d.split_first()?;
        d = rest;
        let who = string(&mut d)?;
        let service = string(&mut d)?;
        let method = string(&mut d)?;
        let (&signed, rest) = d.split_first()?;
        d = rest;
        let _algorithm = string(&mut d)?;
        let blob = string(&mut d)?;
        Some((session, kind, who, service, method, signed, blob))
    })();
    let Some((session, kind, who, service, method, signed, blob)) = parts else { return false };
    d.is_empty()
        && !session.is_empty()
        && session.len() <= 64
        && kind == USERAUTH_REQUEST
        && who == user.as_bytes()
        && service == b"ssh-connection"
        && method == b"publickey"
        && signed == 1
        && blob == key
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(out: &mut Vec<u8>, s: &[u8]) {
        out.extend((s.len() as u32).to_be_bytes());
        out.extend(s);
    }

    fn to_sign(user: &str, service: &str, method: &str, key: &[u8]) -> Vec<u8> {
        let mut d = Vec::new();
        put(&mut d, &[7; 32]);
        d.push(USERAUTH_REQUEST);
        put(&mut d, user.as_bytes());
        put(&mut d, service.as_bytes());
        put(&mut d, method.as_bytes());
        d.push(1);
        put(&mut d, b"ssh-ed25519");
        put(&mut d, key);
        d
    }

    #[test]
    fn only_a_login_as_the_user_with_the_key_is_signed() {
        let key = b"the key";
        assert!(check_to_sign(&to_sign("josh", "ssh-connection", "publickey", key), "josh", key));
        assert!(!check_to_sign(&to_sign("root", "ssh-connection", "publickey", key), "josh", key));
        assert!(!check_to_sign(&to_sign("josh", "other", "publickey", key), "josh", key));
        assert!(!check_to_sign(&to_sign("josh", "ssh-connection", "password", key), "josh", key));
        assert!(!check_to_sign(&to_sign("josh", "ssh-connection", "publickey", b"another"), "josh", key));
        // Anything after it, or cut short, or nothing at all.
        let mut longer = to_sign("josh", "ssh-connection", "publickey", key);
        longer.push(0);
        assert!(!check_to_sign(&longer, "josh", key));
        let whole = to_sign("josh", "ssh-connection", "publickey", key);
        assert!(!check_to_sign(&whole[..whole.len() - 1], "josh", key));
        assert!(!check_to_sign(b"", "josh", key));
    }

    #[test]
    fn answers_are_bounded() {
        let failed = Answer::Failed { code: "made_up".into(), message: format!("a\u{7}{}", "x".repeat(900)) };
        let Answer::Failed { code: c, message } = failed.checked().unwrap() else { panic!() };
        assert_eq!(c, code::FAILED);
        assert_eq!(message.chars().count(), MAX_MESSAGE);
        assert!(!message.contains('\u{7}'));
        let entry = |name: &str| RemoteEntry { name: name.into(), dir: false, size: 1, mtime: 0 };
        let names = ["ok.txt", "", ".", "..", "a/b", "bell\u{7}", &"n".repeat(300)];
        let Answer::Entries { entries } =
            Answer::Entries { entries: names.iter().map(|n| entry(n)).collect() }.checked().unwrap()
        else {
            panic!()
        };
        assert_eq!(entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["ok.txt"]);
        let many = Answer::Entries { entries: (0..=MAX_ENTRIES).map(|i| entry(&i.to_string())).collect() };
        assert!(many.checked().is_err());
        assert!(Answer::Path { path: "relative".into() }.checked().is_err());
        assert!(Answer::Path { path: "/home/josh".into() }.checked().is_ok());
    }

    #[test]
    fn passwords_never_show() {
        let r = Request::SignIn {
            name: "box:22".into(),
            user: "josh".into(),
            host_key: "k".into(),
            password: Secret("hunter2".into()),
            add_key: None,
        };
        assert!(!format!("{r:?}").contains("hunter2"));
        assert!(serde_json::to_string(&r).unwrap().contains("\"password\":\"hunter2\""));
    }

    #[tokio::test]
    async fn frames_round_trip_and_big_ones_are_refused() {
        let (mut a, mut b) = tokio::io::duplex(1 << 16);
        let send_it = async {
            send(&mut a, &Request::Write { path: "/x".into() }, b"text").await.unwrap();
        };
        let (_, got) = tokio::join!(send_it, recv::<_, Request>(&mut b));
        let (header, body) = got.unwrap().unwrap();
        assert_eq!(header, Request::Write { path: "/x".into() });
        assert_eq!(body, b"text");
        // A length past the cap is refused before anything is allocated.
        let mut wire = Vec::new();
        wire.extend((MAX_HEADER + 1).to_le_bytes());
        assert!(recv::<_, Request>(&mut wire.as_slice()).await.is_err());
        let big = vec![0u8; MAX_BODY as usize + 1];
        assert!(send(&mut Vec::new(), &Request::Write { path: "/x".into() }, &big).await.is_err());
        // Closed between frames.
        assert!(recv::<_, Request>(&mut [].as_slice()).await.unwrap().is_none());
    }
}
