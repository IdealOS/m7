//! session's methods on the bus: starting and stopping apps, and opening
//! documents in them.
//!
//! session claims the name `session`. `launch` starts an installed app (an `App`
//! document in the database) in its own `app-host` process, with a bus connection
//! that identifies it by its app id, or restarts it if it's running. Only trusted
//! connections (system services and tools) may call these. `info`, which says
//! what's running, is for anyone that reaches session (apps need `service:session`).
//!
//! `open` shows a document in the app that opens its type (the `opens` of its
//! manifest), starting the app if it isn't running. The app is granted read
//! access to that one document, so a reader needs no standing grant to read
//! every PDF. An app may open only a document it can read itself. The app hears
//! of each document on its `opens` stream, which it keeps open while it runs;
//! documents opened before it asks wait for it.

use serde::{Deserialize, Serialize};

/// The name session claims.
pub const SERVICE: &str = "session";

/// session's methods.
///
/// | method   | params        | result       |
/// |----------|---------------|--------------|
/// | `launch` | [`AppParams`] | null         |
/// | `stop`   | [`AppParams`] | null         |
/// | `apps`   | none          | [`AppsResult`] |
/// | `info`   | none          | [`InfoResult`] |
/// | `open`   | [`OpenInAppParams`] | [`OpenedIn`] |
/// | `opens`  | none, streamed (apps) | an [`OpenedDoc`] part per document |
pub mod method {
    pub const LAUNCH: &str = "launch";
    pub const STOP: &str = "stop";
    pub const APPS: &str = "apps";
    pub const INFO: &str = "info";
    pub const OPEN: &str = "open";
    pub const OPENS: &str = "opens";
}

/// How many opened documents wait for an app that isn't listening yet; the
/// oldest go first.
pub const MAX_WAITING_OPENS: usize = 16;

/// Result of `info`: about this device and system.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InfoResult {
    /// idealos's version.
    pub version: String,
    pub hostname: String,
    /// The kernel's name and release, such as `Linux 6.12.58`.
    pub kernel: String,
    /// The CPU architecture, such as `aarch64`.
    pub machine: String,
    /// Seconds since the system started.
    pub uptime_secs: u64,
    /// Services session is running, by name.
    pub services: Vec<String>,
}

/// Params of `launch` and `stop`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AppParams {
    /// The app id, such as `org.idealos.notes`.
    pub app: String,
}

/// Params of `open`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OpenInAppParams {
    /// The document's id.
    pub doc: String,
}

/// Result of `open`: the app it was opened in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OpenedIn {
    pub app: String,
}

/// A part of an app's `opens` stream: a document to show.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OpenedDoc {
    pub doc: String,
    /// The document's type, such as `Document`.
    #[serde(rename = "type")]
    pub doc_type: String,
}

/// Result of `apps`: the apps session is running.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AppsResult {
    pub running: Vec<String>,
}
