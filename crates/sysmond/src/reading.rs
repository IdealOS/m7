//! A reading: every counter sysmond looks at, at one moment. Two readings make a
//! [`Sample`] ([`sample`]), with rates over the time between them.

use std::path::{Path, PathBuf};

use protocol::sysmon::{
    Cpu, Disk, Gpu, GpuEngine, MAX_PROCESSES, Memory, NetInterface, Process, ProcessSort, Sample,
    SampleParams, Volume,
};

use crate::parse::{self, CpuTimes, DiskCounters, GpuCounters, MemInfo, NetCounters};

/// Counters at one moment.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    /// When it was taken, in seconds on sysmond's own monotonic clock.
    pub at: f64,
    pub uptime: f64,
    pub cpu: CpuTimes,
    pub cores: Vec<CpuTimes>,
    pub load: [f32; 3],
    pub memory: MemInfo,
    pub gpu: Option<GpuReading>,
    pub volumes: Vec<Volume>,
    pub disks: Vec<DiskCounters>,
    pub net: Vec<NetCounters>,
    pub process_count: u32,
    /// Each process, if they were read this time.
    pub processes: Option<Vec<ProcReading>>,
    /// Clock ticks per second, for process CPU time.
    pub ticks_per_sec: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GpuReading {
    pub driver: String,
    /// V3D's counters; None for a GPU whose driver keeps none.
    pub counters: Option<GpuCounters>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProcReading {
    pub pid: u32,
    pub start: u64,
    pub name: String,
    pub app: Option<String>,
    pub ticks: u64,
    pub memory: u64,
    pub threads: u32,
}

/// Where to read from: `/` on a device, or a directory laid out like it (the
/// tests' fixtures).
#[derive(Debug, Clone)]
pub struct ProcFs {
    pub root: PathBuf,
    /// Filesystems to report the space of, by mount point.
    pub mounts: Vec<String>,
    pub page_size: u64,
    pub ticks_per_sec: f64,
}

impl ProcFs {
    /// The running system's.
    pub fn system() -> ProcFs {
        // SAFETY: sysconf only reads configuration values.
        let (page, tick) = unsafe { (libc::sysconf(libc::_SC_PAGESIZE), libc::sysconf(libc::_SC_CLK_TCK)) };
        ProcFs {
            root: PathBuf::from("/"),
            mounts: vec!["/".into(), "/data".into()],
            page_size: if page > 0 { page as u64 } else { 4096 },
            ticks_per_sec: if tick > 0 { tick as f64 } else { 100.0 },
        }
    }

    fn path(&self, p: &str) -> PathBuf {
        self.root.join(p.trim_start_matches('/'))
    }

    fn text(&self, p: &str) -> Option<String> {
        std::fs::read_to_string(self.path(p)).ok()
    }

    /// Read every counter, and each process's too if `processes`. Fails only
    /// without `/proc/stat` (not Linux, or no `/proc`).
    pub fn read(&self, at: f64, processes: bool) -> Result<Reading, String> {
        let stat =
            self.text("proc/stat").ok_or_else(|| format!("cannot read {:?}", self.path("proc/stat")))?;
        let (cpu, cores) = parse::stat(&stat);
        let block: Vec<String> = list(&self.path("sys/block"));
        let disks = self
            .text("proc/diskstats")
            .map(|t| parse::diskstats(&t, |n| parse::real_disk(n) && block.iter().any(|b| b == n)))
            .unwrap_or_default();
        let pids = pids(&self.path("proc"));
        Ok(Reading {
            at,
            uptime: self.text("proc/uptime").map(|t| parse::uptime(&t)).unwrap_or(0.0),
            cpu,
            cores,
            load: self.text("proc/loadavg").map(|t| parse::loadavg(&t)).unwrap_or_default(),
            memory: self.text("proc/meminfo").map(|t| parse::meminfo(&t)).unwrap_or_default(),
            gpu: self.gpu(),
            volumes: self.volumes(),
            disks,
            net: self.text("proc/net/dev").map(|t| parse::net_dev(&t)).unwrap_or_default(),
            process_count: pids.len() as u32,
            processes: processes.then(|| pids.iter().filter_map(|&pid| self.process(pid)).collect()),
            ticks_per_sec: self.ticks_per_sec,
        })
    }

    /// The GPU: the DRM card with V3D's `gpu_stats`, else the first card (a
    /// display-only driver like the Pi's vc4 is no GPU, so it's passed over).
    fn gpu(&self) -> Option<GpuReading> {
        let mut cards: Vec<String> = list(&self.path("sys/class/drm"))
            .into_iter()
            .filter(|n| {
                n.strip_prefix("card").is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
            })
            .collect();
        cards.sort();
        let mut found = None;
        for card in cards {
            let dev = self.path(&format!("sys/class/drm/{card}/device"));
            let Some(driver) = drm_driver(&dev) else { continue };
            if let Some(counters) =
                std::fs::read_to_string(dev.join("gpu_stats")).ok().and_then(|t| parse::gpu_stats(&t))
            {
                return Some(GpuReading { driver, counters: Some(counters) });
            }
            if found.is_none() && !driver.starts_with("vc4") {
                found = Some(GpuReading { driver, counters: None });
            }
        }
        found
    }

    /// Space on each mount, leaving out ones that aren't there or are the same
    /// filesystem as one before (no `/data` partition).
    fn volumes(&self) -> Vec<Volume> {
        let mut seen = Vec::new();
        let mut out = Vec::new();
        for mount in &self.mounts {
            let path = self.path(mount);
            let Ok(meta) = std::fs::metadata(&path) else { continue };
            let dev = std::os::unix::fs::MetadataExt::dev(&meta);
            if seen.contains(&dev) {
                continue;
            }
            seen.push(dev);
            if let Some(v) = statvfs(&path, mount) {
                out.push(v);
            }
        }
        out
    }

    fn process(&self, pid: u32) -> Option<ProcReading> {
        let s = parse::pid_stat(&self.text(&format!("proc/{pid}/stat"))?)?;
        let cmdline = std::fs::read(self.path(&format!("proc/{pid}/cmdline"))).unwrap_or_default();
        let (name, app) = parse::process_name(&s.comm, &cmdline);
        Some(ProcReading {
            pid,
            start: s.start,
            name,
            app,
            ticks: s.ticks,
            memory: s.rss_pages * self.page_size,
            threads: s.threads,
        })
    }
}

/// The kernel driver behind a DRM card's `device`. A virtio GPU's card hangs off
/// the PCI function, whose driver is only the transport (`virtio-pci`); the GPU's
/// own driver (`virtio_gpu`) is on the function's `virtio<N>` child.
fn drm_driver(dev: &Path) -> Option<String> {
    let driver = |p: &Path| {
        std::fs::read_link(p.join("driver"))
            .ok()
            .and_then(|l| l.file_name().map(|n| n.to_string_lossy().into_owned()))
    };
    let mut virtio: Vec<String> = list(dev).into_iter().filter(|n| n.starts_with("virtio")).collect();
    virtio.sort();
    virtio.iter().find_map(|v| driver(&dev.join(v))).or_else(|| driver(dev))
}

fn list(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .map(|d| d.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default()
}

fn pids(proc: &Path) -> Vec<u32> {
    let mut pids: Vec<u32> = list(proc).iter().filter_map(|n| n.parse().ok()).collect();
    pids.sort_unstable();
    pids
}

fn statvfs(path: &Path, mount: &str) -> Option<Volume> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: a zeroed statvfs is a valid out-parameter, and `c` is NUL-terminated.
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    #[allow(clippy::unnecessary_cast)] // the field types differ between Linux and macOS
    let (frsize, blocks, bfree, bavail) =
        (s.f_frsize as u64, s.f_blocks as u64, s.f_bfree as u64, s.f_bavail as u64);
    Some(Volume {
        mount: mount.to_owned(),
        total: blocks * frsize,
        available: bavail * frsize,
        used: blocks.saturating_sub(bfree) * frsize,
    })
}

/// The sample from `prev` to `now`: rates over the time between them, and every
/// process `now` read (unsorted; see [`view`]). A process `prev` didn't see (or
/// that took over an old pid) shows no CPU yet.
pub fn sample(prev: &Reading, now: &Reading) -> Sample {
    let secs = (now.at - prev.at).max(1e-3);
    let share = |a: CpuTimes, b: CpuTimes| {
        let total = b.total.saturating_sub(a.total);
        if total == 0 {
            0.0
        } else {
            (b.busy.saturating_sub(a.busy) as f64 / total as f64).clamp(0.0, 1.0) as f32
        }
    };
    let rate = |a: u64, b: u64| b.saturating_sub(a) as f64 / secs;
    let m = now.memory;
    let processes = match (&prev.processes, &now.processes) {
        (Some(before), Some(after)) => after
            .iter()
            .map(|p| {
                let was = before.iter().find(|b| b.pid == p.pid && b.start == p.start);
                let ticks = was.map_or(0, |b| p.ticks.saturating_sub(b.ticks));
                Process {
                    pid: p.pid,
                    name: p.name.clone(),
                    app: p.app.clone(),
                    cpu: (ticks as f64 / now.ticks_per_sec / secs) as f32,
                    memory: p.memory,
                    threads: p.threads,
                }
            })
            .collect(),
        _ => Vec::new(),
    };
    Sample {
        uptime_secs: now.uptime,
        interval_secs: secs,
        cpu: Cpu {
            busy: share(prev.cpu, now.cpu),
            cores: now
                .cores
                .iter()
                .enumerate()
                .map(|(i, c)| prev.cores.get(i).map_or(0.0, |p| share(*p, *c)))
                .collect(),
            load: now.load,
        },
        memory: Memory {
            total: m.total,
            available: m.available,
            used: m.total.saturating_sub(m.available),
            cached: m.cached,
            swap_total: m.swap_total,
            swap_used: m.swap_total.saturating_sub(m.swap_free),
        },
        gpu: now.gpu.as_ref().map(|g| gpu(prev.gpu.as_ref(), g)),
        volumes: now.volumes.clone(),
        disks: now
            .disks
            .iter()
            .map(|d| {
                let was = prev.disks.iter().find(|p| p.name == d.name);
                Disk {
                    name: d.name.clone(),
                    read_rate: was.map_or(0.0, |p| rate(p.read, d.read)),
                    write_rate: was.map_or(0.0, |p| rate(p.written, d.written)),
                    read_total: d.read,
                    written_total: d.written,
                }
            })
            .collect(),
        net: now
            .net
            .iter()
            .map(|n| {
                let was = prev.net.iter().find(|p| p.name == n.name);
                NetInterface {
                    name: n.name.clone(),
                    rx_rate: was.map_or(0.0, |p| rate(p.rx, n.rx)),
                    tx_rate: was.map_or(0.0, |p| rate(p.tx, n.tx)),
                    rx_total: n.rx,
                    tx_total: n.tx,
                }
            })
            .collect(),
        process_count: now.process_count,
        processes,
    }
}

/// Each engine's runtime over the elapsed GPU time, and the busiest as `busy`.
fn gpu(prev: Option<&GpuReading>, now: &GpuReading) -> Gpu {
    let (Some(b), Some(a)) = (&now.counters, prev.and_then(|p| p.counters.as_ref())) else {
        let measured = now.counters.is_some();
        return Gpu {
            driver: now.driver.clone(),
            busy: measured.then_some(0.0),
            engines: now
                .counters
                .iter()
                .flat_map(|c| &c.engines)
                .map(|(n, _)| GpuEngine { name: n.clone(), busy: 0.0 })
                .collect(),
        };
    };
    let elapsed = b.timestamp.saturating_sub(a.timestamp);
    let engines: Vec<GpuEngine> = b
        .engines
        .iter()
        .map(|(name, runtime)| {
            let before = a.engines.iter().find(|(n, _)| n == name).map_or(*runtime, |(_, r)| *r);
            let busy =
                if elapsed == 0 { 0.0 } else { runtime.saturating_sub(before) as f64 / elapsed as f64 };
            GpuEngine { name: name.clone(), busy: busy.clamp(0.0, 1.0) as f32 }
        })
        .collect();
    let busy = engines.iter().map(|e| e.busy).fold(0.0, f32::max);
    Gpu { driver: now.driver.clone(), busy: Some(busy), engines }
}

/// `full` as asked for: its processes sorted and cut to the number wanted.
pub fn view(full: &Sample, params: &SampleParams) -> Sample {
    let limit = params.processes.min(MAX_PROCESSES) as usize;
    let mut out = Sample { processes: Vec::new(), ..full.clone() };
    if limit == 0 {
        return out;
    }
    let mut procs = full.processes.clone();
    match params.sort {
        ProcessSort::Cpu => procs.sort_by(|a, b| b.cpu.total_cmp(&a.cpu).then(b.memory.cmp(&a.memory))),
        ProcessSort::Memory => procs.sort_by(|a, b| b.memory.cmp(&a.memory).then(b.cpu.total_cmp(&a.cpu))),
    }
    procs.truncate(limit);
    out.processes = procs;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pi4() -> ProcFs {
        ProcFs {
            root: concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/pi4").into(),
            mounts: vec!["/".into()],
            page_size: 4096,
            ticks_per_sec: 100.0,
        }
    }

    #[test]
    fn a_reading_of_a_pi_4() {
        let r = pi4().read(1.0, true).unwrap();
        assert_eq!(r.cores.len(), 4);
        assert_eq!(r.disks.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["mmcblk0"]);
        assert_eq!(r.net.len(), 2);
        let gpu = r.gpu.as_ref().unwrap();
        assert_eq!(gpu.driver, "v3d", "the card with gpu_stats, not vc4");
        assert!(gpu.counters.is_some());
        assert_eq!(r.process_count, 3);
        let procs = r.processes.as_ref().unwrap();
        let app = procs.iter().find(|p| p.pid == 566).unwrap();
        assert_eq!(app.app.as_deref(), Some("org.idealos.counter"));
        let c = procs.iter().find(|p| p.pid == 505).unwrap();
        assert_eq!(c.memory, 9253 * 4096);
        assert_eq!(r.volumes.len(), 1, "the fixture directory's filesystem, as /");
        assert!(pi4().read(1.0, false).unwrap().processes.is_none());
        let none = ProcFs { root: "/nonexistent".into(), ..pi4() };
        assert!(none.read(0.0, false).is_err());
    }

    #[test]
    fn a_virtio_gpu_is_named_by_its_own_driver_not_the_pci_transport() {
        // As QEMU lays it out: card0's device is the PCI function (driver virtio-pci),
        // with the GPU's driver on its virtio0 child.
        let qemu = ProcFs { root: concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/qemu").into(), ..pi4() };
        assert_eq!(qemu.gpu(), Some(GpuReading { driver: "virtio_gpu".into(), counters: None }));
    }

    /// The fixture reading, with every counter moved on by `secs` of work.
    fn later(r: &Reading, secs: f64) -> Reading {
        let mut n = r.clone();
        n.at += secs;
        n.cpu = CpuTimes { busy: r.cpu.busy + 100, total: r.cpu.total + 400 };
        n.cores[0] = CpuTimes { busy: r.cores[0].busy + 100, total: r.cores[0].total + 100 };
        n.disks[0].read += 1_000_000;
        n.net[1].tx += 500;
        let g = n.gpu.as_mut().unwrap().counters.as_mut().unwrap();
        g.timestamp += 1_000_000_000;
        g.engines[1].1 += 250_000_000; // render: a quarter of the second
        g.engines[0].1 += 50_000_000;
        let procs = n.processes.as_mut().unwrap();
        procs[1].ticks += 50; // the compositor: half a core
        procs[2].start += 1; // pid 566 is now a different process
        procs[2].ticks += 1000;
        n
    }

    #[test]
    fn rates_over_the_interval() {
        let a = pi4().read(10.0, true).unwrap();
        let b = later(&a, 2.0);
        let s = sample(&a, &b);
        assert_eq!(s.interval_secs, 2.0);
        assert_eq!(s.cpu.busy, 0.25);
        assert_eq!(s.cpu.cores[0], 1.0);
        assert_eq!(s.cpu.cores[1], 0.0, "no time passed on core 1's counters");
        assert_eq!(s.disks[0].read_rate, 500_000.0);
        assert_eq!(s.disks[0].write_rate, 0.0);
        assert_eq!(s.net[1].tx_rate, 250.0);
        let gpu = s.gpu.unwrap();
        assert_eq!(gpu.busy, Some(0.25));
        assert_eq!(gpu.engines[0].busy, 0.05);
        assert_eq!(s.memory.used, s.memory.total - s.memory.available);
        let compositor = s.processes.iter().find(|p| p.pid == 505).unwrap();
        assert_eq!(compositor.cpu, 0.25, "50 ticks at 100/s over 2 s");
        let reused = s.processes.iter().find(|p| p.pid == 566).unwrap();
        assert_eq!(reused.cpu, 0.0, "a new process behind an old pid starts from nothing");
    }

    #[test]
    fn counters_that_go_backwards_read_as_zero() {
        let a = pi4().read(0.0, false).unwrap();
        let mut b = a.clone();
        b.at = 1.0;
        b.disks[0].read = 0;
        b.cpu.busy = 0;
        let s = sample(&a, &b);
        assert_eq!(s.disks[0].read_rate, 0.0);
        assert_eq!(s.cpu.busy, 0.0);
        assert!(s.processes.is_empty(), "no processes unless both readings have them");
    }

    #[test]
    fn a_gpu_without_counters_is_not_measured() {
        let mut a = pi4().read(0.0, false).unwrap();
        a.gpu = Some(GpuReading { driver: "virtio_gpu".into(), counters: None });
        let s = sample(&a, &Reading { at: 1.0, ..a.clone() });
        assert_eq!(s.gpu, Some(Gpu { driver: "virtio_gpu".into(), busy: None, engines: vec![] }));
    }

    #[test]
    fn views_sort_and_cut_the_processes() {
        let a = pi4().read(0.0, true).unwrap();
        let full = sample(&a, &later(&a, 1.0));
        assert!(view(&full, &SampleParams::default()).processes.is_empty());
        let by_cpu = view(&full, &SampleParams { processes: 2, sort: ProcessSort::Cpu });
        assert_eq!(by_cpu.processes.iter().map(|p| p.pid).collect::<Vec<_>>(), [505, 566]);
        let by_mem = view(&full, &SampleParams { processes: 1, sort: ProcessSort::Memory });
        assert_eq!(by_mem.processes[0].pid, 505);
        assert_eq!(view(&full, &SampleParams { processes: 999, ..Default::default() }).processes.len(), 3);
    }
}
