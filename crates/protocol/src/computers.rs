//! The user's other computers, whose mouse and keyboard may control this device, as
//! if they were plugged in here (#1284).
//!
//! `computersd` claims `computers`, and Settings reaches it with the
//! `service:computers` grant. While it's on, it listens on the home network, encrypted,
//! to computers that sync through the same vault (`crates/computer-link`). The first
//! time one asks for control it's listed and waits; the user allows it in Settings, and
//! can remove it. The desktop shows when one is in control, and the user can end that
//! there (`control_start` in [`crate::scene`]).
//!
//! A Mac may also show its messages here (#1335), which is a switch, and a permission, of
//! its own: neither gives the other. When it's taken back, or the switch is turned off,
//! the messages go from this device.

use serde::{Deserialize, Serialize};

/// The name computersd claims.
pub const SERVICE: &str = "computers";

/// The most computers listed.
pub const MAX_COMPUTERS: usize = 16;

/// computersd's methods.
///
/// | method   | params            | result |
/// |----------|-------------------|--------|
/// | `status` | none              | [`ComputersStatus`] |
/// | `watch`  | none              | streamed [`ComputersStatus`]: now, then on each change |
/// | `set`    | [`SetParams`]     | [`ComputersStatus`] (`not_set_up` without a vault to turn one on with) |
/// | `allow`  | [`ComputerParams`] | [`ComputersStatus`] (`not_found` if it hasn't asked) |
/// | `remove` | [`ComputerParams`] | [`ComputersStatus`]; ends its control, or erases its messages here. It's listed again, not allowed, if it asks again |
pub mod method {
    pub const STATUS: &str = "status";
    pub const WATCH: &str = "watch";
    pub const SET: &str = "set";
    pub const ALLOW: &str = "allow";
    pub const REMOVE: &str = "remove";
}

/// computersd's error codes, besides the bus's own.
pub mod code {
    /// There's no such computer.
    pub const NOT_FOUND: &str = "not_found";
    /// This device has no vault, which is what tells the user's computers apart.
    pub const NOT_SET_UP: &str = "not_set_up";
    /// It couldn't be done; the message says why.
    pub const FAILED: &str = "failed";
}

/// Params of `set`: what isn't there stays as it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SetParams {
    /// Whether the allowed computers may control this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<bool>,
    /// Whether the allowed computers' messages are shown here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub messages: Option<bool>,
}

/// What a computer may do here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "ComputerPermission"))]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    /// Control this one with its mouse and keyboard.
    #[default]
    Control,
    /// Show its messages.
    Messages,
}

/// Params of `allow` and `remove`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ComputerParams {
    pub key: String,
    /// What to allow, or to take back. Control if it isn't said.
    #[serde(default)]
    pub permission: Permission,
}

/// Result of `status`, and each part of `watch`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ComputersStatus {
    /// Whether the allowed computers may control this one. It stays so when the device
    /// restarts.
    pub on: bool,
    /// Whether the allowed computers' messages are shown here, which stays too.
    #[serde(default)]
    pub messages: bool,
    /// Why it isn't listening although one of them is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// Those allowed, and those waiting to be, oldest first.
    pub computers: Vec<LendingComputer>,
}

/// A computer that has asked for something.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LendingComputer {
    /// Its public key, in hex.
    pub key: String,
    /// What it calls itself.
    pub name: String,
    /// Whether it may control this one. None if it hasn't asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control: Option<bool>,
    /// It's in control now.
    #[serde(default)]
    pub controlling: bool,
    /// Whether its messages may be shown here. None if it hasn't asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub messages: Option<bool>,
    /// It's connected to pass on its messages.
    #[serde(default)]
    pub sharing: bool,
    /// When it last connected, in milliseconds since the Unix epoch.
    pub seen: i64,
}
