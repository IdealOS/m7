//! A reading: every counter sysmond looks at, at one moment. Two readings make a
//! [`Sample`] ([`sample`]), with rates over the time between them.

use std::path::{Path, PathBuf};

use protocol::db::LoadResult;
use protocol::sysmon::{
    Battery, Cma, Cpu, Database, Disk, Gpu, GpuEngine, GpuMemory, MAX_PROCESSES, Memory, NetInterface,
    Process, ProcessGpuMemory, ProcessSort, Sample, SampleParams, Volume,
};

use crate::parse::{self, CpuTimes, DiskCounters, DrmClient, GpuCounters, MemInfo, NetCounters};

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
    /// What dbd says it has done. Asked over the bus, so not by [`ProcFs::read`].
    pub database: Option<LoadResult>,
    pub battery: Option<Battery>,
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
    /// The DRM clients it has open, each once.
    pub drm: Vec<DrmClient>,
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
            database: None,
            battery: self.battery(),
            net: self.text("proc/net/dev").map(|t| parse::net_dev(&t)).unwrap_or_default(),
            process_count: pids.len() as u32,
            processes: processes.then(|| pids.iter().filter_map(|&pid| self.process(pid)).collect()),
            ticks_per_sec: self.ticks_per_sec,
        })
    }

    /// The battery, or None without one.
    pub fn battery(&self) -> Option<Battery> {
        crate::battery::read(&self.path("sys/class/power_supply"))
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
        // A kernel thread (no command line) has no descriptors to look through.
        let drm = if cmdline.is_empty() { Vec::new() } else { self.drm_clients(pid) };
        Some(ProcReading {
            pid,
            start: s.start,
            name,
            app,
            ticks: s.ticks,
            memory: s.rss_pages * self.page_size,
            threads: s.threads,
            drm,
        })
    }

    /// The DRM clients process `pid` has open, each once however many descriptors it
    /// has for it. Only a descriptor on a DRM device has its `fdinfo` read: the
    /// kernel walks all of a client's buffers to write one.
    fn drm_clients(&self, pid: u32) -> Vec<DrmClient> {
        let mut clients: Vec<DrmClient> = Vec::new();
        let Ok(fds) = std::fs::read_dir(self.path(&format!("proc/{pid}/fd"))) else { return clients };
        for fd in fds.flatten() {
            let on_drm = std::fs::read_link(fd.path())
                .is_ok_and(|to| to.as_os_str().as_encoded_bytes().starts_with(b"/dev/dri/"));
            if !on_drm {
                continue;
            }
            let info = self.path(&format!("proc/{pid}/fdinfo")).join(fd.file_name());
            let client = std::fs::read_to_string(info).ok().and_then(|t| parse::drm_fdinfo(&t));
            if let Some(c) = client.filter(|c| !clients.iter().any(|had| same_client(had, c))) {
                clients.push(c);
            }
        }
        clients.sort_by_key(|c| c.id);
        clients
    }
}

fn same_client(a: &DrmClient, b: &DrmClient) -> bool {
    a.id == b.id && a.device == b.device && a.driver == b.driver
}

/// What process `p` has of the GPU's memory: None if no client of its says.
pub(crate) fn process_gpu_memory(p: &ProcReading) -> Option<ProcessGpuMemory> {
    p.drm.iter().filter_map(|c| c.memory).fold(None, |sum: Option<ProcessGpuMemory>, m| {
        let mut s = sum.unwrap_or_default();
        s.total += m.total;
        s.shared += m.shared;
        if let Some(r) = m.resident {
            *s.resident.get_or_insert(0) += r;
        }
        Some(s)
    })
}

/// The GPU memory of every process together, each client once even when two processes
/// have it open. [`GpuMemory`] says why this is two bounds rather than a figure. None
/// if no client says: with none open at all, whether the driver would is unknown.
pub(crate) fn gpu_memory(processes: &[ProcReading]) -> Option<GpuMemory> {
    let mut seen: Vec<&DrmClient> = Vec::new();
    let (mut private, mut shared, mut most_shared) = (0, 0, 0);
    for c in processes.iter().flat_map(|p| &p.drm) {
        let Some(m) = c.memory else { continue };
        if seen.iter().any(|s| same_client(s, c)) {
            continue;
        }
        seen.push(c);
        private += m.total.saturating_sub(m.shared);
        shared += m.shared;
        most_shared = m.shared.max(most_shared);
    }
    (!seen.is_empty()).then(|| GpuMemory {
        at_least: private + most_shared,
        at_most: private + shared,
        clients: seen.len() as u32,
    })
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
                    gpu_memory: process_gpu_memory(p),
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
            cma: m.cma.map(|(total, free)| Cma { total, free }),
        },
        gpu: now.gpu.as_ref().map(|g| Gpu {
            memory: now.processes.as_deref().and_then(gpu_memory),
            ..gpu(prev.gpu.as_ref(), g)
        }),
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
                    busy: was.map_or(0.0, |p| part(d.busy_ms.saturating_sub(p.busy_ms) as f64, secs * 1e3)),
                    wait_ms: was.map_or(0.0, |p| {
                        let requests = d.requests.saturating_sub(p.requests).max(1);
                        (d.requests_ms.saturating_sub(p.requests_ms) as f64 / requests as f64) as f32
                    }),
                    read_total: d.read,
                    written_total: d.written,
                }
            })
            .collect(),
        database: prev.database.as_ref().zip(now.database.as_ref()).and_then(|(a, b)| database(a, b)),
        battery: now.battery,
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

/// `some` as a share of `all`, 0 to 1.
fn part(some: f64, all: f64) -> f32 {
    if all > 0.0 { (some / all).clamp(0.0, 1.0) as f32 } else { 0.0 }
}

/// How busy dbd was from `a` to `b`, by its own clock: an answer that took long to come
/// says no less. None if it started again in between.
fn database(a: &LoadResult, b: &LoadResult) -> Option<Database> {
    let ms = b.up_ms - a.up_ms;
    if ms <= 0.0 {
        return None;
    }
    let rate = |a: u64, b: u64| b.saturating_sub(a) as f64 / ms * 1e3;
    let store_busy = part(b.store_busy_ms - a.store_busy_ms, ms);
    let readers_busy = part(b.readers_busy_ms - a.readers_busy_ms, ms * f64::from(b.readers));
    Some(Database {
        busy: store_busy.max(readers_busy),
        store_busy,
        readers_busy,
        reads: rate(a.reads, b.reads),
        writes: rate(a.writes, b.writes),
        waiting: b.waiting,
        read_rate: a.disk_read.zip(b.disk_read).map(|(a, b)| rate(a, b)),
        write_rate: a.disk_written.zip(b.disk_written).map(|(a, b)| rate(a, b)),
    })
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
            memory: None,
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
    Gpu { driver: now.driver.clone(), busy: Some(busy), engines, memory: None }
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
        ProcessSort::Gpu => {
            let gpu = |p: &Process| p.gpu_memory.map(|m| m.total);
            procs.sort_by(|a, b| {
                gpu(b).cmp(&gpu(a)).then(b.cpu.total_cmp(&a.cpu)).then(b.memory.cmp(&a.memory))
            });
        }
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
        // Its display card (vc4) writes no client; its first open of the V3D card
        // allocated nothing; its render node has the lot. The shared part is, to the
        // byte, the seven display buffers the kernel listed beside it.
        assert_eq!(c.drm.iter().map(|d| d.id).collect::<Vec<_>>(), [2760, 2761]);
        assert_eq!(c.drm[1].memory.unwrap().shared, 3 * 20_697_088 + 2 * 19_816_448 + 2 * 245_760);
        let m = process_gpu_memory(c).unwrap();
        assert_eq!((m.total, m.shared), (211_528 << 10, 99_820 << 10));
        assert_eq!(m.resident, Some(m.total - m.shared), "V3D leaves imported buffers out");
        assert!(app.drm.is_empty(), "an app draws through the compositor");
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
        n.disks[0].requests += 20;
        n.disks[0].requests_ms += 90;
        n.disks[0].busy_ms += 500;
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
        assert_eq!((s.disks[0].busy, s.disks[0].wait_ms), (0.25, 4.5));
        assert_eq!(s.database, None, "nobody asked it");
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
    fn the_databases_load_is_measured_by_its_own_clock() {
        let a = LoadResult {
            up_ms: 10_000.0,
            reads: 100,
            writes: 10,
            store_busy_ms: 400.0,
            readers_busy_ms: 900.0,
            readers: 2,
            waiting: 0,
            disk_read: None,
            disk_written: Some(1000),
        };
        let b = LoadResult {
            up_ms: 12_000.0,
            reads: 180,
            writes: 16,
            store_busy_ms: 1400.0,
            readers_busy_ms: 1300.0,
            waiting: 3,
            disk_written: Some(541_000),
            ..a.clone()
        };
        let d = database(&a, &b).unwrap();
        assert_eq!((d.store_busy, d.readers_busy, d.busy), (0.5, 0.1, 0.5));
        assert_eq!((d.reads, d.writes, d.waiting), (40.0, 3.0, 3));
        assert_eq!((d.read_rate, d.write_rate), (None, Some(270_000.0)));
        assert_eq!(database(&b, &a), None, "it started again");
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
        assert_eq!(
            s.gpu,
            Some(Gpu { driver: "virtio_gpu".into(), busy: None, engines: vec![], memory: None })
        );
    }

    fn client(id: u64, total: u64, shared: u64) -> DrmClient {
        let memory = Some(parse::DrmMemory { total, shared, resident: Some(total) });
        DrmClient { driver: "v3d".into(), device: None, id, memory }
    }

    fn holding(drm: Vec<DrmClient>) -> ProcReading {
        ProcReading { pid: 1, start: 0, name: "p".into(), app: None, ticks: 0, memory: 0, threads: 1, drm }
    }

    #[test]
    fn a_processs_gpu_memory_is_its_clients_together() {
        let p = holding(vec![client(1, 100, 40), client(2, 10, 0)]);
        let m = ProcessGpuMemory { total: 110, shared: 40, resident: Some(110) };
        assert_eq!(process_gpu_memory(&p), Some(m));
        assert_eq!(process_gpu_memory(&holding(vec![])), None, "the GPU isn't open");
        let unsaid = DrmClient { memory: None, ..client(1, 0, 0) };
        assert_eq!(process_gpu_memory(&holding(vec![unsaid.clone()])), None, "not measured, not 0");
        assert_eq!(gpu_memory(&[holding(vec![unsaid])]), None);
        assert_eq!(gpu_memory(&[holding(vec![])]), None);
    }

    #[test]
    fn the_device_total_counts_each_client_once_and_bounds_what_they_share() {
        // The compositor has the browser's 30 of shared frames among its own 50.
        let compositor = holding(vec![client(1, 100, 50)]);
        let browser = holding(vec![client(2, 70, 30)]);
        let m = gpu_memory(&[compositor.clone(), browser.clone()]).unwrap();
        assert_eq!(m, GpuMemory { at_least: 50 + 40 + 50, at_most: 170, clients: 2 });
        // A descriptor passed on to a third process is still the same client.
        let passed = holding(vec![client(2, 70, 30)]);
        assert_eq!(gpu_memory(&[compositor, browser, passed]), Some(m));
        // The same id on another device is another client.
        let mut other = client(1, 5, 0);
        other.device = Some("0000:03:00.0".into());
        let two = gpu_memory(&[holding(vec![client(1, 7, 0), other])]).unwrap();
        assert_eq!((two.at_least, two.clients), (12, 2));
    }

    #[test]
    fn most_gpu_memory_first_and_those_without_last() {
        let mut a = pi4().read(0.0, true).unwrap();
        for p in a.processes.as_mut().unwrap() {
            p.drm = match p.pid {
                566 => vec![client(1, 100, 0)],
                2 => vec![client(2, 0, 0)],
                _ => vec![],
            };
        }
        let full = sample(&a, &later(&a, 1.0));
        let v = view(&full, &SampleParams { processes: 3, sort: ProcessSort::Gpu });
        assert_eq!(v.processes.iter().map(|p| p.pid).collect::<Vec<_>>(), [566, 2, 505]);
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
