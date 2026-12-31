//! A pretend device for development on a Mac (which has no `/proc`) and for
//! tests: four cores, a V3D GPU, an SD card, Wi-Fi and a dozen processes, all
//! busy in slow waves so graphs have something to show.

use protocol::db::LoadResult;
use protocol::sysmon::{Battery, Volume};

use crate::parse::{CpuTimes, DiskCounters, DrmClient, DrmMemory, GpuCounters, MemInfo, NetCounters};
use crate::reading::{GpuReading, ProcReading, Reading};

const GIB: u64 = 1 << 30;
const MIB: u64 = 1 << 20;
const TICKS: f64 = 100.0;

/// The processes with the GPU open: name, and MiB of buffers of its own and shared.
/// The web pages' frames, the browser's 60 MiB, are among the compositor's shared.
const GPU: &[(&str, u64, u64)] = &[("compositor", 96, 120), ("browser-host", 48, 60)];

/// The processes it pretends to run: name, app, memory in MiB, typical CPU in cores.
const PROCESSES: &[(&str, Option<&str>, u64, f64)] = &[
    ("compositor", None, 92, 0.18),
    ("browser-host", None, 210, 0.10),
    ("dbd", None, 24, 0.03),
    ("busd", None, 6, 0.02),
    ("app-host", Some("org.moxon-os.monitor"), 18, 0.04),
    ("app-host", Some("org.moxon-os.music"), 22, 0.02),
    ("audiod", None, 12, 0.03),
    ("app-host", Some("org.moxon-os.notes"), 16, 0.005),
    ("NetworkManager", None, 9, 0.004),
    ("netd", None, 5, 0.001),
    ("session", None, 3, 0.001),
    ("sh", None, 1, 0.0),
];

/// Its state: the counters so far.
pub struct Fake {
    reading: Reading,
}

impl Default for Fake {
    fn default() -> Fake {
        Fake {
            reading: Reading {
                at: 0.0,
                uptime: 3600.0,
                cpu: CpuTimes::default(),
                cores: vec![CpuTimes::default(); 4],
                load: [0.4, 0.3, 0.2],
                memory: MemInfo {
                    total: 1843 * MIB,
                    available: GIB,
                    cached: 400 * MIB,
                    swap_total: 0,
                    swap_free: 0,
                    cma: Some((512 * MIB, 96 * MIB)),
                },
                gpu: Some(GpuReading {
                    driver: "v3d".into(),
                    counters: Some(GpuCounters {
                        timestamp: 0,
                        engines: ["bin", "render", "tfu", "csd", "cache_clean", "cpu"]
                            .iter()
                            .map(|n| (n.to_string(), 0))
                            .collect(),
                    }),
                }),
                volumes: vec![
                    Volume { mount: "/".into(), total: 975 * MIB, available: 605 * MIB, used: 302 * MIB },
                    Volume { mount: "/data".into(), total: 28 * GIB, available: 24 * GIB, used: 3 * GIB },
                ],
                disks: vec![DiskCounters {
                    name: "mmcblk0".into(),
                    read: 180 * MIB,
                    written: 40 * MIB,
                    requests: 0,
                    requests_ms: 0,
                    busy_ms: 0,
                }],
                database: Some(LoadResult {
                    readers: 2,
                    disk_read: Some(0),
                    disk_written: Some(0),
                    ..LoadResult::default()
                }),
                battery: None,
                net: vec![
                    NetCounters { name: "eth0".into(), rx: 0, tx: 0 },
                    NetCounters { name: "wlan0".into(), rx: 110 * MIB, tx: 2 * MIB },
                ],
                process_count: 0,
                processes: Some(
                    PROCESSES
                        .iter()
                        .enumerate()
                        .map(|(i, (name, app, mib, _))| ProcReading {
                            pid: 400 + 7 * i as u32,
                            start: 600 + i as u64,
                            name: name.to_string(),
                            app: app.map(str::to_owned),
                            ticks: 0,
                            memory: mib * MIB,
                            threads: 1 + (i as u32 % 4),
                            drm: GPU
                                .iter()
                                .filter(|(n, _, _)| n == name)
                                .map(|&(_, private, shared)| DrmClient {
                                    driver: "v3d".into(),
                                    device: None,
                                    id: 1 + i as u64,
                                    memory: Some(DrmMemory {
                                        total: (private + shared) * MIB,
                                        shared: shared * MIB,
                                        resident: Some((private + shared) * MIB),
                                    }),
                                })
                                .collect(),
                        })
                        .collect(),
                ),
                ticks_per_sec: TICKS,
            },
        }
    }
}

/// A slow wave between 0 and 1, different for each `seed`.
fn wave(t: f64, seed: f64) -> f64 {
    let w = 0.5 + 0.3 * (t * 0.21 + seed * 1.7).sin() + 0.2 * (t * 0.93 + seed * 3.1).sin();
    w.clamp(0.0, 1.0)
}

impl Fake {
    /// The pretend device, with `battery` in it.
    pub fn with_battery(battery: Battery) -> Fake {
        let mut fake = Fake::default();
        fake.reading.battery = Some(battery);
        fake
    }

    pub fn battery(&self) -> Option<Battery> {
        self.reading.battery
    }

    /// The counters at `at` seconds: everything moved on since the last reading.
    pub fn read(&mut self, at: f64, processes: bool) -> Reading {
        let r = &mut self.reading;
        let dt = (at - r.at).max(0.0);
        r.at = at;
        r.uptime += dt;
        let ticks = dt * TICKS;
        let mut all = CpuTimes::default();
        for (i, core) in r.cores.iter_mut().enumerate() {
            let busy = (0.08 + 0.55 * wave(at, i as f64).powi(2)) * ticks;
            core.busy += busy.round() as u64;
            core.total += ticks.round() as u64;
            all.busy += core.busy;
            all.total += core.total;
        }
        r.cpu = all;
        let used = 700.0 + 180.0 * wave(at * 0.3, 9.0);
        r.memory.available = r.memory.total - (used as u64) * MIB;
        if let Some(g) = r.gpu.as_mut().and_then(|g| g.counters.as_mut()) {
            let ns = (dt * 1e9) as u64;
            g.timestamp += ns;
            g.engines[0].1 += (ns as f64 * 0.04 * wave(at, 5.0)) as u64;
            g.engines[1].1 += (ns as f64 * (0.1 + 0.5 * wave(at, 6.0).powi(3))) as u64;
        }
        r.disks[0].read += (dt * 2.0 * MIB as f64 * wave(at * 0.7, 2.0).powi(6)) as u64;
        r.disks[0].written += (dt * 0.6 * MIB as f64 * wave(at * 0.5, 3.0).powi(4)) as u64;
        let requests = (dt * 60.0 * wave(at * 0.5, 3.0).powi(2)).ceil() as u64;
        r.disks[0].requests += requests;
        r.disks[0].requests_ms += requests * (2 + (6.0 * wave(at * 0.4, 5.0)) as u64);
        r.disks[0].busy_ms += (dt * 450.0 * wave(at * 0.5, 3.0).powi(2)) as u64;
        if let Some(d) = r.database.as_mut() {
            d.up_ms += dt * 1e3;
            d.reads += (dt * 45.0 * wave(at * 0.7, 2.0)) as u64;
            d.writes += (dt * 9.0 * wave(at * 0.5, 3.0)) as u64;
            d.store_busy_ms += dt * 300.0 * wave(at * 0.5, 3.0).powi(2);
            d.readers_busy_ms += dt * 400.0 * wave(at * 0.7, 2.0).powi(3);
            d.disk_read = d.disk_read.map(|b| b + (dt * MIB as f64 * wave(at * 0.7, 2.0).powi(6)) as u64);
            d.disk_written =
                d.disk_written.map(|b| b + (dt * 0.4 * MIB as f64 * wave(at * 0.5, 3.0).powi(4)) as u64);
        }
        r.net[1].rx += (dt * 400_000.0 * wave(at * 0.8, 4.0).powi(3)) as u64;
        r.net[1].tx += (dt * 40_000.0 * wave(at * 0.6, 7.0)) as u64;
        // Windows opening and closing: the compositor's own buffers come and go.
        let windows = (60.0 * wave(at * 0.4, 8.0)) as u64 * MIB;
        r.memory.cma = Some((512 * MIB, 60 * MIB + (50.0 * wave(at * 0.2, 1.0)) as u64 * MIB));
        if let Some(procs) = r.processes.as_mut() {
            if let Some(m) = procs[0].drm[0].memory.as_mut() {
                m.total = (GPU[0].1 + GPU[0].2) * MIB + windows;
                m.resident = Some(m.total);
            }
            for (p, (_, _, _, cpu)) in procs.iter_mut().zip(PROCESSES) {
                p.ticks += (ticks * cpu * (0.5 + wave(at, p.pid as f64))).round() as u64;
            }
        }
        r.process_count = 96;
        let mut out = r.clone();
        if !processes {
            out.processes = None;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reading::sample;

    #[test]
    fn the_pretend_device_is_busy_but_never_overflows() {
        let mut f = Fake::default();
        let mut prev = f.read(0.0, true);
        for i in 1..120 {
            let now = f.read(i as f64, true);
            let s = sample(&prev, &now);
            assert!(s.cpu.busy > 0.0 && s.cpu.busy <= 1.0, "{}", s.cpu.busy);
            assert!(s.cpu.cores.iter().all(|c| (0.0..=1.0).contains(c)));
            let gpu = s.gpu.unwrap();
            assert!((0.0..=1.0).contains(&gpu.busy.unwrap()) && gpu.busy != Some(0.0));
            let held = gpu.memory.unwrap();
            assert_eq!((held.clients, held.at_most - held.at_least), (2, 60 * MIB));
            assert!((0.0..=1.0).contains(&s.disks[0].busy) && s.disks[0].wait_ms < 10.0);
            let db = s.database.unwrap();
            assert!(db.busy > 0.0 && db.busy < 1.0 && db.write_rate.is_some());
            assert!(s.memory.cma.is_some_and(|c| c.free < c.total));
            assert!(s.memory.used > 0 && s.memory.used < s.memory.total);
            assert_eq!(s.processes.len(), PROCESSES.len());
            prev = now;
        }
        assert!(f.read(200.0, false).processes.is_none());
    }
}
