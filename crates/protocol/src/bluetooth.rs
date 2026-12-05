//! Bluetooth: `btd` pairs and connects devices (headphones first), over BlueZ.
//!
//! btd claims `bluetooth`, and apps reach it with the `service:bluetooth` grant
//! (Settings has it). BlueZ keeps pairings, with their keys, on `/data`.
//! Devices are named by their address, `38:C4:3A:17:C7:53`.

use serde::{Deserialize, Serialize};

/// The name btd claims.
pub const SERVICE: &str = "bluetooth";

/// btd's methods.
///
/// | method       | params              | result |
/// |--------------|---------------------|--------|
/// | `status`     | none                | [`BtStatus`] |
/// | `watch`      | none                | streamed [`BtStatus`]es: now, then each change |
/// | `power`      | [`PowerParams`]     | null |
/// | `scan`       | [`ScanParams`]      | null; found devices join `status` |
/// | `pair`       | [`AddressParams`]   | null, once paired, trusted and connected (or an error) |
/// | `connect`    | [`AddressParams`]   | null, once connected |
/// | `disconnect` | [`AddressParams`]   | null |
/// | `forget`     | [`AddressParams`]   | null: unpaired and removed |
pub mod method {
    pub const STATUS: &str = "status";
    pub const WATCH: &str = "watch";
    pub const POWER: &str = "power";
    pub const SCAN: &str = "scan";
    pub const PAIR: &str = "pair";
    pub const CONNECT: &str = "connect";
    pub const DISCONNECT: &str = "disconnect";
    pub const FORGET: &str = "forget";
}

/// Error codes btd sends, besides the broker's.
pub mod code {
    /// No BlueZ, or no Bluetooth adapter, or it's switched off.
    pub const UNAVAILABLE: &str = "unavailable";
    /// Pairing or connecting failed: the device went away, or refused.
    pub const FAILED: &str = "failed";
    /// No device with that address is known (paired, or found by a scan).
    pub const NOT_FOUND: &str = "not_found";
}

/// What a device is, from what it says it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum BtKind {
    /// Headphones, earbuds, speakers: something to play sound to.
    Audio,
    /// Keyboards, mice, game controllers.
    Input,
    Phone,
    Computer,
    Other,
}

/// A device btd knows: paired, or found by a scan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BtDevice {
    /// Its address, `38:C4:3A:17:C7:53`: how requests name it.
    pub address: String,
    /// Its name ("AirPods Pro"), or the address if it has none.
    pub name: String,
    pub kind: BtKind,
    pub paired: bool,
    pub connected: bool,
    /// For an audio device: whether it's connected for music (A2DP), so that
    /// it's a sound output. A headset can be connected without it.
    pub audio: bool,
}

/// Result of `status`, and each part of `watch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BtStatus {
    /// There's a Bluetooth adapter (and BlueZ to drive it).
    pub present: bool,
    /// The adapter is switched on.
    pub powered: bool,
    /// A scan is running.
    pub scanning: bool,
    /// Paired devices, then those a scan found: audio first, then by name.
    /// Unnamed devices a scan finds (beacons, mostly) are left out.
    pub devices: Vec<BtDevice>,
}

/// Params of `power`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PowerParams {
    pub on: bool,
}

/// Params of `scan`: start looking for devices (it stops by itself after
/// [`SCAN_SECONDS`]), or stop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ScanParams {
    pub on: bool,
}

/// How long a scan runs, unless stopped sooner.
pub const SCAN_SECONDS: u64 = 30;

/// Params of the methods that act on one device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AddressParams {
    pub address: String,
}
