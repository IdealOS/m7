//! Jellyfin: `jellyfind` keeps a Jellyfin server's video library as documents.
//!
//! Apps need only the database, as with mail and feeds. Once signed in, jellyfind
//! keeps one `JellyfinServer` document saying which server and user, how the
//! last sync went and whether one is running, and a `JellyfinItem` for each of
//! the server's libraries of films, shows and home videos and for every film,
//! series, season, episode and video in them, each with a poster (a cached
//! blob, see `cache_blob` in [`crate::db`]). An episode the server says to watch
//! next has its place in that list, from 0, in `nextUp`. It syncs when signed in, every
//! [`SYNC_SECS`], and when asked. Signing out forgets the sign-in and deletes
//! the documents.
//!
//! The password goes from the app straight to jellyfind, which signs in with it
//! and forgets it: only the access token the server gives back is kept, in
//! secretsd, where no app can read it. It's sent only to the server it came
//! from, and never logged.
//!
//! Playing: the app asks for a ticket for an item (`play`), and opens it with
//! videod (`open` with the ticket, see [`crate::video`]), which trades it with
//! jellyfind for the stream's address (`redeem`, videod only). The address holds
//! the access token, so it never reaches the app. The stream is the server's
//! file as it is ("direct play") when it can be: the Pi 4 decodes H.264 up to
//! 1080p. An item in another format (HEVC, 4K) the server converts as it plays
//! ([`RedeemResult::live`]). Sound that can't be decoded here (AC-3, DTS: common
//! on DVD rips) it converts too, while the picture still comes straight from the
//! file: `redeem` gives a second address for the sound, a live stream.
//!
//! `play` also says which sound and subtitle tracks the item has, and takes the
//! ones to play. Subtitles are drawn into the picture by the server, so choosing
//! some has it convert the picture whatever its format. As it
//! plays the app says where it is (`progress`, then `stopped`), which jellyfind
//! tells the server, so the place carries over to the user's other Jellyfin
//! apps, and keeps on the item's document.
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
/// | `watch`  | none, streamed  | parts: [`Status`], now and as it changes (at most every 100 ms), with a sync's `progress` |
/// | `play`   | [`PlayParams`]  | [`PlayResult`]: a ticket for videod's `open` |
/// | `describe` | [`DescribeParams`] | [`VideoInfo`](crate::video::VideoInfo): what the item's file holds |
/// | `redeem` | [`RedeemParams`] | [`RedeemResult`]: the stream's address; videod only |
/// | `progress` | [`ProgressParams`] | null: the server is told where playing is |
/// | `stopped`  | [`ProgressParams`] | null: the server is told playing stopped there |
pub mod method {
    pub const LOGIN: &str = "login";
    pub const LOGOUT: &str = "logout";
    pub const SYNC: &str = "sync";
    pub const STATUS: &str = "status";
    pub const WATCH: &str = "watch";
    pub const PLAY: &str = "play";
    pub const DESCRIBE: &str = "describe";
    pub const REDEEM: &str = "redeem";
    pub const PROGRESS: &str = "progress";
    pub const STOPPED: &str = "stopped";
}

/// How long a ticket from `play` lasts, in seconds.
pub const TICKET_SECS: u64 = 120;

/// Error codes jellyfind answers with, besides the bus's own.
pub mod code {
    /// The server couldn't be reached, or answered with something that isn't Jellyfin.
    pub const UNREACHABLE: &str = "unreachable";
    /// The server turned down the user and password.
    pub const DENIED: &str = "denied";
    /// Not signed in.
    pub const SIGNED_OUT: &str = "signed_out";
    /// The item is in a format this device can't play, and the server won't convert it.
    pub const NOT_PLAYABLE: &str = "not_playable";
}

/// Params of `play`: an item, by its id on the server (`jid`), and how to play it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PlayParams {
    pub item: String,
    /// The sound track to play, by its [`Track::index`]; the server's choice for
    /// the user if not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<i64>,
    /// The subtitles to draw into the picture; none if not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<i64>,
    /// Where it's to play from, in seconds: a server converting it starts there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<f64>,
    /// Have the server convert it even if this device should play the file as it is:
    /// it was tried, and couldn't be.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub convert: bool,
}

/// Params of `describe`: an item, by its id on the server (`jid`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DescribeParams {
    pub item: String,
}

/// A sound or subtitle track.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Track {
    /// The server's number for it, for [`PlayParams`].
    pub index: i64,
    /// What it is, for the user: "English - AC3 - 5.1".
    pub label: String,
}

/// Result of `play`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayResult {
    /// For videod's `open`, once, within [`TICKET_SECS`].
    pub ticket: String,
    /// Where the user stopped last time, in seconds, if they did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<f64>,
    /// Something to tell the user: its sound can't be played, say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// The sound and subtitle tracks it has, and the ones it plays with.
    #[serde(default)]
    pub audio_tracks: Vec<Track>,
    #[serde(default)]
    pub subtitle_tracks: Vec<Track>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<i64>,
    /// The server converts the picture.
    #[serde(default)]
    pub converted: bool,
    /// What it converts the sound to (`mp3`), if it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound_converted: Option<String>,
}

/// Params of `redeem`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RedeemParams {
    pub ticket: String,
}

/// Result of `redeem`: a file that takes Range requests, or with `live`, the
/// playlist of a film the server converts as it plays. And when the sound can't
/// be played from it, a stream of the sound converted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RedeemResult {
    pub url: String,
    /// For audiod's `sound` in place of `url`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<crate::audio::SoundParams>,
    /// `url` is a playlist (HTTP Live Streaming, MPEG-TS segments of H.264).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<Live>,
}

/// A film converted as it plays.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Live {
    /// Where it's to play from first, in seconds.
    pub start: f64,
    /// It has sound: [`RedeemResult::sound`], as the playlist's own isn't played.
    pub sound: bool,
}

/// Params of `progress` and `stopped`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProgressParams {
    pub item: String,
    /// Seconds in.
    pub position: f64,
    #[serde(default)]
    pub paused: bool,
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
    /// How far the sync under way has got, in libraries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<crate::progress::Progress>,
}
