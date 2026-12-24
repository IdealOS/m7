//! Sched: `schedd` wakes apps at times they ask for, running them if they
//! aren't (epic #951). The Clock app's alarms and timers go off this way.
//!
//! schedd claims `sched`, and apps reach it with the `service:sched` grant. An
//! app `set`s a [`Wakeup`]: a key of its own choosing, a time, and a small
//! note to itself. Setting a key again moves it. When a wakeup is due, schedd
//! sends it on the app's `wakeups` stream; if the app isn't listening, schedd
//! asks session to `launch` it and holds the wakeup until it listens, so an app
//! should listen as it starts. Once sent, a wakeup is gone: a repeating alarm
//! sets its next one when it goes off.
//!
//! An app sees and changes only its own wakeups. Tools and system services may
//! act for an app by naming it in `as`, and may `list` every app's wakeups;
//! without `as`, their wakeups are their connection's own, and nothing is
//! launched for them. An app holding the `wakeups` capability (the Activity
//! Monitor) may `list` every app's too, without their notes, which are the
//! business of the app that set them.
//!
//! Wakeups are kept on disk, so they survive schedd, session and the device
//! restarting. One that came due while the device was off is sent when schedd
//! starts, with its own `at`, so the app can tell it's late (an alarm hours
//! late shouldn't ring as if it were on time). One the app never collects is
//! dropped [`KEEP_DUE_MS`] after it came due.
//!
//! Times are wall-clock milliseconds since the Unix epoch, so a wakeup is
//! still right when the clock is set (by ntpd at boot, say) after it was made.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The name schedd claims.
pub const SERVICE: &str = "sched";

/// Most wakeups one app may have set at once.
pub const MAX_WAKEUPS: usize = 100;

/// The longest key, in bytes.
pub const MAX_KEY: usize = 128;

/// The largest note, in bytes of JSON.
pub const MAX_NOTE: usize = 2048;

/// How long a due wakeup waits for its app to listen before it's dropped:
/// one day.
pub const KEEP_DUE_MS: i64 = 24 * 60 * 60 * 1000;

/// schedd's methods.
///
/// | method    | params           | result |
/// |-----------|------------------|--------|
/// | `set`     | [`SetWakeupParams`] | null: replaces the app's wakeup with that key |
/// | `cancel`  | [`WakeupKeyParams`] | null, whether or not it was set |
/// | `list`    | none (`all: true` for every app's: tools, and apps holding `wakeups`) | [`WakeupsResult`] |
/// | `wakeups` | none, streamed (apps) | a [`Wakeup`] part as each comes due, those already due first |
pub mod method {
    pub const SET: &str = "set";
    pub const CANCEL: &str = "cancel";
    pub const LIST: &str = "list";
    pub const WAKEUPS: &str = "wakeups";
}

/// A time an app asked to be woken.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Wakeup {
    /// The app's name for it: `alarm:3`, say. At most [`MAX_KEY`] bytes.
    pub key: String,
    /// When, in milliseconds since the Unix epoch.
    pub at: i64,
    /// Whatever the app wants back with it, at most [`MAX_NOTE`] bytes of JSON.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub note: Value,
    /// Whose it is (`list` with `all` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
}

/// `set`'s params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SetWakeupParams {
    pub key: String,
    /// When, in milliseconds since the Unix epoch. A time already past comes
    /// due at once.
    pub at: i64,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub note: Value,
}

/// `cancel`'s params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WakeupKeyParams {
    pub key: String,
}

/// `list`'s params.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ListWakeupsParams {
    /// Every app's wakeups, each with its `app`: tools and system services, and
    /// apps holding the `wakeups` capability (who get no notes).
    #[serde(default)]
    pub all: bool,
}

/// `list`'s result: the wakeups not yet due, soonest first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WakeupsResult {
    pub wakeups: Vec<Wakeup>,
}

/// schedd's error codes, besides the bus's.
pub mod code {
    /// The app has [`super::MAX_WAKEUPS`] wakeups set already.
    pub const TOO_MANY: &str = "too_many";
}
