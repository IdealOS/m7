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
/// | `battery` | none | [`BatteryStatus`]; streamed: now, then as it changes |
/// | `activity` | none | [`ActivityList`](crate::activity::ActivityList); streamed: now, then as it changes |
pub mod method {
    pub const SAMPLE: &str = "sample";
    pub const WATCH: &str = "watch";
    /// The battery alone: much cheaper to follow than `watch`.
    pub const BATTERY: &str = "battery";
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
    /// Most GPU memory first; processes with none last, busiest first.
    Gpu,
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
    /// The database service, or null when it isn't answering (or has only just begun to).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<Database>,
    /// The device's battery, or null on one without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub battery: Option<Battery>,
    /// Network interfaces other than loopback.
    pub net: Vec<NetInterface>,
    /// How many processes are running.
    pub process_count: u32,
    /// The processes asked for, in the order asked for.
    #[serde(default)]
    pub processes: Vec<Process>,
}

/// The answer to `battery`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BatteryStatus {
    /// Null on a device without a battery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub battery: Option<Battery>,
}

/// The battery the device runs from; several count as one. A mouse's or a
/// headset's own isn't here.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Battery {
    /// How full it is, 0 to 100.
    pub percent: u8,
    pub state: BatteryState,
    /// Whether the device is plugged in.
    pub plugged_in: bool,
    /// Seconds until it's empty (discharging) or full (charging), at the present
    /// rate; null when the battery doesn't say how fast that is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secs_left: Option<u64>,
    /// Watts going out of it (discharging) or into it (charging).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watts: Option<f32>,
    /// What it holds when full, of what it held when new (0 to 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<f32>,
    /// How many times it's been charged and used up; the most of several.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cycles: Option<u32>,
}

/// What the battery is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum BatteryState {
    Charging,
    Discharging,
    Full,
    /// Plugged in, and held where it is.
    NotCharging,
    Unknown,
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
    /// The kernel's contiguous memory (CMA), which on a Pi holds the display's
    /// buffers. Null on a kernel that keeps none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cma: Option<Cma>,
}

/// The contiguous memory area (CMA), in bytes. Part of `Memory::total`, not beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Cma {
    pub total: u64,
    /// What nothing holds at all. The kernel lends free CMA to the page cache and
    /// takes it back when a buffer needs it, so a small figure here doesn't mean
    /// that it has run out.
    pub free: u64,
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
    /// The memory its buffers take, over every process. Read along with the
    /// processes, so it can be null when none are asked for, and is where the kernel's driver doesn't say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<GpuMemory>,
}

/// The memory the GPU's buffers take, over every process, in bytes, from the DRM
/// `fdinfo` of each open client.
///
/// The kernel gives each client's sizes and not which buffers they are, so a buffer
/// that two clients share can't be recognised, and the total is an estimate between
/// two bounds. `at_least` counts every client's own memory, and of the shared only
/// the client with the most of it: exact when one client (the compositor) holds
/// every shared buffer. `at_most` counts each client's shared memory as its own.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GpuMemory {
    pub at_least: u64,
    pub at_most: u64,
    /// How many clients (opens of the GPU's device) that is.
    pub clients: u32,
}

/// The GPU memory of one process's clients, in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ProcessGpuMemory {
    /// Every buffer it has open, those it shares included.
    pub total: u64,
    /// Of `total`, the buffers shared with another process or device, such as a web
    /// page's frames or the display's. They count in each process that has them.
    pub shared: u64,
    /// Of `total`, what has memory behind it now, as the driver counts it (V3D
    /// leaves out buffers imported from elsewhere, so there it's `total - shared`);
    /// null where it doesn't say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resident: Option<u64>,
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
    /// The share of the time (0 to 1) it had anything to do. An SD card does one thing
    /// at a time, so near 1 it can't keep up; an SSD could still take more.
    pub busy: f32,
    /// How long a read or write took on average, its wait in the queue included, in ms;
    /// 0 with none.
    pub wait_ms: f32,
    /// Bytes since the device started.
    pub read_total: u64,
    pub written_total: u64,
}

/// How busy the database service (`dbd`) was.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Database {
    /// The larger of `store_busy` and `readers_busy`: near 1, requests wait.
    pub busy: f32,
    /// The share of the time (0 to 1) its one thread that writes was working. It also
    /// refreshes live queries.
    pub store_busy: f32,
    /// The same for the threads that only read, taken together.
    pub readers_busy: f32,
    /// Requests answered a second.
    pub reads: f64,
    pub writes: f64,
    /// Requests waiting their turn when it was asked.
    pub waiting: u32,
    /// Bytes per second it had read from and written to the disk; null where the kernel
    /// doesn't count them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_rate: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write_rate: Option<f64>,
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
    /// Its GPU memory. Null when it doesn't have the GPU open, or where the kernel's
    /// driver doesn't say (then `Gpu::memory` is null too).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_memory: Option<ProcessGpuMemory>,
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
    fn an_unmeasured_gpu_leaves_busy_and_memory_out() {
        let g = Gpu { driver: "virtio_gpu".into(), busy: None, engines: vec![], memory: None };
        assert_eq!(serde_json::to_value(&g).unwrap(), json!({"driver": "virtio_gpu", "engines": []}));
    }
}
