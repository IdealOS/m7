//! System monitoring: `sysmond` reads how busy the device is from `/proc` and
//! `/sys`, which sandboxed apps can't see.
//!
//! sysmond claims `sysmon`, and apps reach it with the `service:sysmon` grant (the
//! Activity Monitor app has it). It reads only while asked: a `sample`, or while a
//! `watch` is open, about every [`INTERVAL_MS`].
//!
//! Rates (CPU, GPU, bytes per second) are over the time since sysmond's previous
//! reading. Processes go out by name (or, for apps, by app id), never with their
//! command lines, which can hold paths or secrets.

use serde::{Deserialize, Serialize};

/// The name sysmond claims.
pub const SERVICE: &str = "sysmon";

/// How often `watch` sends a sample.
pub const INTERVAL_MS: u64 = 1000;

/// Most processes a sample lists.
pub const MAX_PROCESSES: u32 = 200;

/// sysmond's methods.
///
/// | method   | params           | result |
/// |----------|------------------|--------|
/// | `sample` | [`SampleParams`] | [`Sample`] |
/// | `watch`  | [`SampleParams`] | streamed [`Sample`]s: now, then one every [`INTERVAL_MS`] |
/// | `activity` | none | [`ActivityList`](crate::activity::ActivityList); streamed: now, then as it changes |
pub mod method {
    pub const SAMPLE: &str = "sample";
    pub const WATCH: &str = "watch";
    /// The background work going on across the system (see [`crate::activity`]).
    pub const ACTIVITY: &str = "activity";
}

/// How to order the processes in a sample.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum ProcessSort {
    /// Busiest first.
    #[default]
    Cpu,
    /// Largest resident memory first.
    Memory,
}

/// Params of `sample` and `watch`. All optional: `{}` or null asks for no processes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SampleParams {
    /// List this many processes (at most [`MAX_PROCESSES`]); 0 lists none.
    #[serde(default)]
    pub processes: u32,
    #[serde(default)]
    pub sort: ProcessSort,
}

/// How busy the device is: one reading, with rates since the one before.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Sample {
    /// Seconds since the device started.
    pub uptime_secs: f64,
    /// Seconds the rates are over.
    pub interval_secs: f64,
    pub cpu: Cpu,
    pub memory: Memory,
    /// The GPU, or null with no GPU device at all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu: Option<Gpu>,
    /// Space on `/` and `/data`.
    pub volumes: Vec<Volume>,
    /// Whole disks (not partitions), with what was read and written.
    pub disks: Vec<Disk>,
    /// Network interfaces other than loopback.
    pub net: Vec<NetInterface>,
    /// How many processes are running.
    pub process_count: u32,
    /// The processes asked for, in the order asked for.
    #[serde(default)]
    pub processes: Vec<Process>,
}

/// CPU use, as a fraction of the time (0 to 1) not idle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Cpu {
    /// All cores together.
    pub busy: f32,
    /// Each core, in order.
    pub cores: Vec<f32>,
    /// Load averages over 1, 5 and 15 minutes.
    pub load: [f32; 3],
}

/// Memory, in bytes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Memory {
    pub total: u64,
    /// What programs could still get without swapping (`MemAvailable`).
    pub available: u64,
    /// `total - available`.
    pub used: u64,
    /// File contents kept in memory, given back when needed.
    pub cached: u64,
    pub swap_total: u64,
    pub swap_used: u64,
}

/// The GPU.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Gpu {
    /// Its kernel driver, such as `v3d` (a Pi 4) or `virtio_gpu` (QEMU).
    pub driver: String,
    /// How busy its busiest engine was (0 to 1), or null where the kernel doesn't
    /// say (only V3D's `gpu_stats` does, so far).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub busy: Option<f32>,
    /// Each engine's share of the time (0 to 1), when `busy` is known: for V3D,
    /// `bin`, `render`, `tfu`, `csd`, `cache_clean` and `cpu`.
    #[serde(default)]
    pub engines: Vec<GpuEngine>,
}

/// One GPU engine (a V3D queue).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GpuEngine {
    pub name: String,
    pub busy: f32,
}

/// A mounted filesystem's space, in bytes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Volume {
    /// Where it's mounted: `/` or `/data`.
    pub mount: String,
    pub total: u64,
    /// What ordinary programs may still write.
    pub available: u64,
    pub used: u64,
}

/// A whole disk, such as `mmcblk0` (the SD card) or `vda`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Disk {
    pub name: String,
    /// Bytes per second over the interval.
    pub read_rate: f64,
    pub write_rate: f64,
    /// Bytes since the device started.
    pub read_total: u64,
    pub written_total: u64,
}

/// A network interface, such as `wlan0` or `eth0`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct NetInterface {
    pub name: String,
    /// Bytes per second over the interval.
    pub rx_rate: f64,
    pub tx_rate: f64,
    /// Bytes since the device started.
    pub rx_total: u64,
    pub tx_total: u64,
}

/// One process.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Process {
    pub pid: u32,
    /// Its program's name, such as `compositor` or `sh`.
    pub name: String,
    /// The app it runs, for an `app-host`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    /// CPU over the interval, in cores: 1.0 is one core kept busy, so it can pass 1
    /// on a multi-core device.
    pub cpu: f32,
    /// Resident memory, in bytes.
    pub memory: u64,
    pub threads: u32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn params_default_to_no_processes() {
        let p: SampleParams = serde_json::from_value(json!({})).unwrap();
        assert_eq!(p, SampleParams { processes: 0, sort: ProcessSort::Cpu });
        let p: SampleParams = serde_json::from_value(json!({"processes": 5, "sort": "memory"})).unwrap();
        assert_eq!(p.sort, ProcessSort::Memory);
    }

    #[test]
    fn an_unmeasured_gpu_leaves_busy_out() {
        let g = Gpu { driver: "virtio_gpu".into(), busy: None, engines: vec![] };
        assert_eq!(serde_json::to_value(&g).unwrap(), json!({"driver": "virtio_gpu", "engines": []}));
    }
}
