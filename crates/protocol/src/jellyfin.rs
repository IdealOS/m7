//! Jellyfin: `jellyfind` keeps a Jellyfin server's video library as documents.
//!
//! Apps need only the database, as with mail and feeds. Once signed in, jellyfind
//! keeps one `JellyfinServer` document saying which server and user, how the
//! last sync went and whether one is running, and a `JellyfinItem` for each of
//! the server's libraries of films, shows and home videos and for every film,
//! series, season, episode and video in them, each with a poster (a cached
//! blob, see `cache_blob` in [`crate::db`]). It syncs when signed in, every
//! [`SYNC_SECS`], and when asked. Signing out forgets the sign-in and deletes
//! the documents.
//!
//! The password goes from the app straight to jellyfind, which signs in with it
//! and forgets it: only the access token the server gives back is kept, in
//! secretsd, where no app can read it. It's sent only to the server it came
//! from, and never logged.
//!
//! jellyfind claims `jellyfin`; apps reach it with the `service:jellyfin` grant.

use serde::{Deserialize, Serialize};

/// The name jellyfind claims.
pub const SERVICE: &str = "jellyfin";

/// The document type saying which server is signed in to, and how syncing goes.
pub const SERVER_TYPE: &str = "JellyfinServer";
/// The document type of a library, film, series, season, episode or video.
pub const ITEM_TYPE: &str = "JellyfinItem";

/// How often the library is synced while signed in, in seconds.
pub const SYNC_SECS: u64 = 15 * 60;

/// jellyfind's methods.
///
/// | method   | params          | result |
/// |----------|-----------------|--------|
/// | `login`  | [`LoginParams`] | [`Status`]: signed in, a first sync started |
/// | `logout` | none            | [`Status`]: signed out, the documents deleted |
/// | `sync`   | none            | [`Status`]: a sync started (or running already) |
/// | `status` | none            | [`Status`] |
pub mod method {
    pub const LOGIN: &str = "login";
    pub const LOGOUT: &str = "logout";
    pub const SYNC: &str = "sync";
    pub const STATUS: &str = "status";
}

/// Error codes jellyfind answers with, besides the bus's own.
pub mod code {
    /// The server couldn't be reached, or answered with something that isn't Jellyfin.
    pub const UNREACHABLE: &str = "unreachable";
    /// The server turned down the user and password.
    pub const DENIED: &str = "denied";
    /// Not signed in.
    pub const SIGNED_OUT: &str = "signed_out";
}

/// Params of `login`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoginParams {
    /// The server, as typed: `https://media.example.com`, `192.168.1.20:8096`.
    pub address: String,
    pub user: String,
    #[serde(default)]
    pub password: String,
}

/// Where jellyfind is.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub signed_in: bool,
    /// The server's address, once signed in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// The server's own name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    pub syncing: bool,
    /// When a sync last finished, in ms since the epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_sync: Option<i64>,
    /// Why the last sync failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
