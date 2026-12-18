//! Remote files: `remoted` reads files on other machines over SSH into
//! `TextDocument`s and writes edits back (epic #960, #959).
//!
//! remoted claims `remote`, and apps reach it with the `service:remote` grant.
//! The device has one SSH key, an ed25519 key remoted makes the first time it's
//! asked for it and keeps in secretsd; `key` gives its public half, to paste
//! into a server's `~/.ssh/authorized_keys`. A server that doesn't take it
//! yet can be signed in to once with its password (`sign_in`), which can add
//! the key to `authorized_keys` for the user, as `ssh-copy-id` does; the
//! password is used for that one login and never kept.
//!
//! Adding a server takes two steps, so the user checks who they're talking
//! to: `probe` connects and answers the server's host key and its fingerprint,
//! and `add` keeps the server with the host key the user agreed to. remoted
//! only ever connects to a server whose host key is still that one; one that
//! changed is refused with [`code::HOST_KEY_CHANGED`].
//!
//! `open` reads a file over SFTP into a `TextDocument` the caller owns, with a
//! [`RemoteSource`] in its `remote` field saying where it came from; opening the same
//! file again finds the same document, so its history carries on. remoted
//! watches every such document and writes its body back about a second
//! ([`WRITE_AFTER_MS`]) after it last changed. Before each write it reads the
//! file again: if it isn't what remoted last read or wrote, someone else
//! changed it, and remoted stops writing that document, marks the conflict in
//! [`RemoteSource::conflict`], and waits for `resolve`. Writes that fail because the
//! server can't be reached are tried again every [`RETRY_MS`], so edits made
//! offline go out once it's back, with the same check.
//!
//! Only UTF-8 text files of at most [`MAX_FILE_BYTES`] are opened.

use serde::{Deserialize, Serialize};

/// The name remoted claims.
pub const SERVICE: &str = "remote";

/// The largest file `open` reads, in bytes.
pub const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;

/// Most servers kept at once.
pub const MAX_SERVERS: usize = 50;

/// Most entries `list` answers for one folder.
pub const MAX_ENTRIES: usize = 5000;

/// How long after a document last changed remoted writes it back.
pub const WRITE_AFTER_MS: u64 = 1000;

/// How long remoted waits before trying again a write that couldn't reach
/// its server.
pub const RETRY_MS: u64 = 5000;

/// The SSH port when a server names none.
pub const DEFAULT_PORT: u16 = 22;

/// remoted's methods.
///
/// | method    | params                | result |
/// |-----------|-----------------------|--------|
/// | `key`     | none                  | [`RemoteKeyResult`]: the device's public key, made on first use |
/// | `servers` | none                  | [`RemoteServersResult`] |
/// | `probe`   | [`RemoteProbeParams`]       | [`RemoteProbeResult`]: the server's host key, to show before `add` |
/// | `add`     | [`AddRemoteServerParams`]   | the [`RemoteServer`] kept |
/// | `remove`  | [`RemoteServerParams`]      | null |
/// | `sign_in` | [`RemoteSignInParams`]      | [`RemoteSignInResult`]: logged in with a password, the key added if asked |
/// | `list`    | [`RemoteListParams`]        | [`RemoteListResult`]: a folder's entries, folders first |
/// | `open`    | [`RemoteOpenParams`]        | [`RemoteOpenResult`]: the document holding the file |
/// | `theirs`  | [`RemoteDocParams`]         | [`RemoteTheirsResult`]: the file as it is on the server now |
/// | `resolve` | [`RemoteResolveParams`]     | null: ends a conflict, keeping one side |
/// | `status`  | [`RemoteDocParams`], streamed | a [`RemoteStatus`] part now and at each change |
pub mod method {
    pub const KEY: &str = "key";
    pub const SERVERS: &str = "servers";
    pub const PROBE: &str = "probe";
    pub const ADD: &str = "add";
    pub const REMOVE: &str = "remove";
    pub const SIGN_IN: &str = "sign_in";
    pub const LIST: &str = "list";
    pub const OPEN: &str = "open";
    pub const THEIRS: &str = "theirs";
    pub const RESOLVE: &str = "resolve";
    pub const STATUS: &str = "status";
}

/// remoted's error codes, besides the bus's own.
pub mod code {
    /// No server with that id.
    pub const NO_SUCH_SERVER: &str = "no_such_server";
    /// The server couldn't be reached (or didn't answer in time).
    pub const UNREACHABLE: &str = "unreachable";
    /// The server's host key isn't the one agreed to when it was added.
    pub const HOST_KEY_CHANGED: &str = "host_key_changed";
    /// The server refused the device's key (it isn't in `authorized_keys`),
    /// or, for `sign_in`, the password.
    pub const AUTH_FAILED: &str = "auth_failed";
    /// No such file or folder on the server, or it may not be read.
    pub const NO_SUCH_FILE: &str = "no_such_file";
    /// The file isn't UTF-8 text.
    pub const NOT_TEXT: &str = "not_text";
    /// The file is larger than [`super::MAX_FILE_BYTES`].
    pub const TOO_BIG: &str = "too_big";
    /// The document isn't one remoted opened.
    pub const NOT_REMOTE: &str = "not_remote";
    /// Already [`super::MAX_SERVERS`] servers.
    pub const TOO_MANY: &str = "too_many";
    /// Something on the device failed: the database, or the key in secretsd.
    pub const FAILED: &str = "failed";
}

/// Result of `key`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteKeyResult {
    /// One `authorized_keys` line: `ssh-ed25519 AAAA… idealos`.
    pub public_key: String,
}

/// A server remoted may connect to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteServer {
    /// remoted's name for it.
    pub id: String,
    /// What the user calls it; the host when they gave no name.
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    /// The host key agreed to, in OpenSSH form (`ssh-ed25519 AAAA…`).
    pub host_key: String,
    /// The host key's SHA-256 fingerprint, as `ssh-keygen -l` shows it.
    pub fingerprint: String,
}

/// Result of `servers`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteServersResult {
    pub servers: Vec<RemoteServer>,
}

/// Params of `probe`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteProbeParams {
    pub host: String,
    /// [`DEFAULT_PORT`] when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
}

/// Result of `probe`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteProbeResult {
    /// The host key the server showed, in OpenSSH form, to pass to `add`.
    pub host_key: String,
    /// Its SHA-256 fingerprint, for the user to check.
    pub fingerprint: String,
}

/// Params of `add`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AddRemoteServerParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    pub user: String,
    /// The host key `probe` answered, which the user agreed to.
    pub host_key: String,
}

/// Params of `remove`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteServerParams {
    pub server: String,
}

/// Params of `sign_in`.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteSignInParams {
    pub server: String,
    /// The user's password on the server: used for one login (password or
    /// keyboard-interactive), never logged or kept.
    pub password: String,
    /// Add the device's key to `~/.ssh/authorized_keys` on the server, so
    /// later logins need no password.
    #[serde(default)]
    pub add_key: bool,
}

/// Never shows the password.
impl std::fmt::Debug for RemoteSignInParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteSignInParams")
            .field("server", &self.server)
            .field("password", &"…")
            .field("add_key", &self.add_key)
            .finish()
    }
}

/// Result of `sign_in`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteSignInResult {
    /// The key was added to `authorized_keys` now (false when it wasn't
    /// asked for, or the file had it already).
    pub key_added: bool,
}

/// Params of `list`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteListParams {
    pub server: String,
    /// The folder; the user's home folder when left out. Relative paths are
    /// from there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// An entry of a folder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteEntry {
    pub name: String,
    /// A folder (or a link to one).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dir: bool,
    #[serde(default)]
    pub size: u64,
    /// When it last changed, in seconds since the Unix epoch.
    #[serde(default)]
    pub mtime: i64,
}

/// Result of `list`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteListResult {
    /// The folder's full path on the server.
    pub path: String,
    /// Folders first, then files, each by name; hidden ones (`.name`) included.
    pub entries: Vec<RemoteEntry>,
}

/// Params of `open`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteOpenParams {
    pub server: String,
    /// The file; relative paths are from the user's home folder.
    pub path: String,
}

/// Result of `open`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteOpenResult {
    /// The `TextDocument`'s id.
    pub doc: String,
}

/// Params of `theirs` and `status`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteDocParams {
    pub doc: String,
}

/// Result of `theirs`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteTheirsResult {
    pub text: String,
}

/// Which side a conflict keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum RemoteKeep {
    /// The document: it's written over the server's file.
    Mine,
    /// The server's file: it replaces the document's body.
    Theirs,
}

/// Params of `resolve`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteResolveParams {
    pub doc: String,
    pub keep: RemoteKeep,
}

/// Where a document's writing stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum RemoteState {
    /// The server has what the document says.
    Saved,
    /// Changed since the last write, which comes soon.
    Unsaved,
    /// Being written.
    Saving,
    /// Changed, but the server can't be reached: it's tried again.
    Offline,
    /// The file changed on the server too: waiting for `resolve`.
    Conflict,
}

/// A part of `status`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteStatus {
    pub state: RemoteState,
    /// What went wrong, when the last write failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A `TextDocument`'s `remote` field: the file it holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteSource {
    /// The [`RemoteServer`]'s id.
    pub server: String,
    /// The file's full path on the server.
    pub path: String,
    /// The SHA-256 (hex) of the file as remoted last read or wrote it.
    pub hash: String,
    /// The file's modification time then, in seconds since the Unix epoch.
    #[serde(default)]
    pub mtime: i64,
    /// Set when the file changed on the server as well as here: the hash of
    /// the server's version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict: Option<String>,
}
