//! Parsers for the `/proc` and `/sys` files sysmond reads. Each takes the file's
//! text and returns raw counters; [`crate::reading`] turns two readings into rates.
//! Lines that don't parse are skipped rather than failing the whole file, since
//! kernels add fields over time.

/// CPU time in clock ticks: busy (everything but idle and iowait) and in all.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuTimes {
    pub busy: u64,
    pub total: u64,
}

/// `/proc/stat`: all cores together, then each core.
pub fn stat(text: &str) -> (CpuTimes, Vec<CpuTimes>) {
    let mut all = CpuTimes::default();
    let mut cores = Vec::new();
    for line in text.lines() {
        let mut words = line.split_ascii_whitespace();
        let Some(name) = words.next() else { continue };
        if !name.starts_with("cpu") {
            continue;
        }
        // user nice system idle iowait irq softirq steal (guest time is already in user).
        let n: Vec<u64> = words.take(8).map_while(|w| w.parse().ok()).collect();
        if n.len() < 4 {
            continue;
        }
        let at = |i: usize| n.get(i).copied().unwrap_or(0);
        let idle = at(3) + at(4);
        let busy = at(0) + at(1) + at(2) + at(5) + at(6) + at(7);
        let times = CpuTimes { busy, total: busy + idle };
        if name == "cpu" {
            all = times;
        } else if name[3..].parse::<u32>().is_ok() {
            cores.push(times);
        }
    }
    (all, cores)
}

/// What sysmond takes from `/proc/meminfo`, in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemInfo {
    pub total: u64,
    pub available: u64,
    pub cached: u64,
    pub swap_total: u64,
    pub swap_free: u64,
}

/// `/proc/meminfo` (values are in kB, meaning KiB).
pub fn meminfo(text: &str) -> MemInfo {
    let mut m = MemInfo::default();
    let mut free = None;
    for line in text.lines() {
        let Some((key, rest)) = line.split_once(':') else { continue };
        let Some(kb) = rest.split_ascii_whitespace().next().and_then(|v| v.parse::<u64>().ok()) else {
            continue;
        };
        let bytes = kb * 1024;
        match key {
            "MemTotal" => m.total = bytes,
            "MemAvailable" => m.available = bytes,
            "MemFree" => free = Some(bytes),
            "Cached" => m.cached = bytes,
            "SwapTotal" => m.swap_total = bytes,
            "SwapFree" => m.swap_free = bytes,
            _ => {}
        }
    }
    // Kernels before 3.14 have no MemAvailable; free memory is the nearest.
    if !text.contains("MemAvailable:") {
        m.available = free.unwrap_or(0);
    }
    m
}

/// Bytes a disk has read and written since boot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskCounters {
    pub name: String,
    pub read: u64,
    pub written: u64,
}

/// `/proc/diskstats`, keeping only the disks `whole` accepts (sysmond passes the
/// names in `/sys/block`, which lists disks but not their partitions). The kernel
/// counts in 512-byte sectors, whatever the disk's own sector size.
pub fn diskstats(text: &str, whole: impl Fn(&str) -> bool) -> Vec<DiskCounters> {
    let mut out = Vec::new();
    for line in text.lines() {
        // major minor name reads merged sectors_read ms writes merged sectors_written ...
        let f: Vec<&str> = line.split_ascii_whitespace().collect();
        if f.len() < 10 || !whole(f[2]) {
            continue;
        }
        let (Ok(read), Ok(written)) = (f[5].parse::<u64>(), f[9].parse::<u64>()) else { continue };
        out.push(DiskCounters { name: f[2].to_owned(), read: read * 512, written: written * 512 });
    }
    out
}

/// Whether a `/sys/block` entry is a disk worth showing: not a RAM disk, loop
/// device or compressed swap.
pub fn real_disk(name: &str) -> bool {
    !["ram", "loop", "zram"].iter().any(|p| name.starts_with(p))
}

/// Bytes an interface has received and sent since boot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetCounters {
    pub name: String,
    pub rx: u64,
    pub tx: u64,
}

/// `/proc/net/dev`, without loopback.
pub fn net_dev(text: &str) -> Vec<NetCounters> {
    let mut out = Vec::new();
    for line in text.lines() {
        // "  wlan0: rx_bytes packets errs drop fifo frame compressed multicast tx_bytes ..."
        let Some((name, rest)) = line.split_once(':') else { continue };
        let name = name.trim();
        if name == "lo" || name.contains(' ') || name.contains('|') {
            continue;
        }
        let n: Vec<u64> = rest.split_ascii_whitespace().map_while(|w| w.parse().ok()).collect();
        if n.len() < 9 {
            continue;
        }
        out.push(NetCounters { name: name.to_owned(), rx: n[0], tx: n[8] });
    }
    out
}

/// V3D's `gpu_stats`: when it was read, and each queue's total runtime, in ns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuCounters {
    pub timestamp: u64,
    pub engines: Vec<(String, u64)>,
}

/// The `gpu_stats` file the v3d driver puts beside its device (Linux 6.8 on):
/// a header, then `queue timestamp jobs runtime` per queue.
pub fn gpu_stats(text: &str) -> Option<GpuCounters> {
    let mut timestamp = None;
    let mut engines = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split_ascii_whitespace().collect();
        if f.len() < 4 {
            continue;
        }
        let (Ok(ts), Ok(runtime)) = (f[1].parse::<u64>(), f[3].parse::<u64>()) else { continue };
        timestamp = Some(timestamp.map_or(ts, |t: u64| t.max(ts)));
        engines.push((f[0].to_owned(), runtime));
    }
    Some(GpuCounters { timestamp: timestamp?, engines })
}

/// `/proc/loadavg`: the 1, 5 and 15 minute load averages.
pub fn loadavg(text: &str) -> [f32; 3] {
    let mut out = [0.0; 3];
    for (slot, word) in out.iter_mut().zip(text.split_ascii_whitespace()) {
        *slot = word.parse().unwrap_or(0.0);
    }
    out
}

/// `/proc/uptime`: seconds since boot.
pub fn uptime(text: &str) -> f64 {
    text.split_ascii_whitespace().next().and_then(|w| w.parse().ok()).unwrap_or(0.0)
}

/// What sysmond takes from `/proc/<pid>/stat`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PidStat {
    pub pid: u32,
    /// The kernel's short name for it (15 bytes at most).
    pub comm: String,
    /// User and system time, in clock ticks.
    pub ticks: u64,
    pub threads: u32,
    /// When it started, in clock ticks since boot: with the pid, it tells a
    /// process from a later one given the same pid.
    pub start: u64,
    /// Resident set size, in pages.
    pub rss_pages: u64,
}

/// `/proc/<pid>/stat`. The name is in parentheses and may itself hold spaces and
/// parentheses, so the fields after it are found from the last `)`.
pub fn pid_stat(text: &str) -> Option<PidStat> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    let pid = text[..open].trim().parse().ok()?;
    let comm = text.get(open + 1..close)?.to_owned();
    // After the name, field 3 (state) is index 0, so field n is index n - 3.
    let f: Vec<&str> = text[close + 1..].split_ascii_whitespace().collect();
    let n = |field: usize| f.get(field - 3).and_then(|w| w.parse::<u64>().ok());
    Some(PidStat {
        pid,
        comm,
        ticks: n(14)? + n(15)?,
        threads: n(20)? as u32,
        start: n(22)?,
        rss_pages: n(24)?,
    })
}

/// A process's name and, for an app-host, its app: the program's file name from
/// the command line (`/proc/<pid>/cmdline`, NUL-separated), else the kernel's
/// name (kernel threads have no command line). Nothing else from the command line
/// is kept.
pub fn process_name(comm: &str, cmdline: &[u8]) -> (String, Option<String>) {
    let args: Vec<&[u8]> = cmdline.split(|&b| b == 0).filter(|a| !a.is_empty()).collect();
    let Some(first) = args.first() else { return (comm.to_owned(), None) };
    let program = String::from_utf8_lossy(first);
    let name = program.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or(comm).to_owned();
    let app = (name == "app-host")
        .then(|| {
            args.windows(2).find(|w| w[0] == b"--app").map(|w| String::from_utf8_lossy(w[1]).into_owned())
        })
        .flatten()
        .filter(|id| valid_app_id(id));
    (name, app)
}

/// An app id as idealos names them: reverse-DNS letters, digits, `.`, `-`, `_`.
fn valid_app_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/pi4");

    fn fixture(path: &str) -> String {
        std::fs::read_to_string(format!("{ROOT}/{path}")).unwrap()
    }

    #[test]
    fn stat_from_a_pi_4() {
        let (all, cores) = stat(&fixture("proc/stat"));
        assert_eq!(cores.len(), 4);
        // cpu  user nice system idle iowait irq softirq steal: busy and idle add up.
        assert!(all.busy > 0 && all.total > all.busy);
        let sum: u64 = cores.iter().map(|c| c.total).sum();
        // The overall line is the cores' sum (to within rounding the kernel does).
        assert!(all.total.abs_diff(sum) <= 4 * 4, "{} vs {sum}", all.total);
    }

    #[test]
    fn stat_counts_iowait_as_idle_and_skips_other_lines() {
        let text =
            "cpu  10 1 5 100 20 2 3 4 0 0\ncpu0 10 1 5 100 20 2 3 4 0 0\nintr 1 2 3\ncpufreq x\nctxt 99\n";
        let (all, cores) = stat(text);
        assert_eq!(all, CpuTimes { busy: 10 + 1 + 5 + 2 + 3 + 4, total: 25 + 120 });
        assert_eq!(cores, vec![all]);
        // An older kernel's four-field line still reads.
        assert_eq!(stat("cpu 1 2 3 4\n").0, CpuTimes { busy: 6, total: 10 });
    }

    #[test]
    fn meminfo_from_a_pi_4() {
        let m = meminfo(&fixture("proc/meminfo"));
        assert_eq!(m.total, 1887700 * 1024);
        assert!(m.available > 0 && m.available < m.total);
        assert_eq!(m.swap_total, 0);
        assert_eq!(meminfo("MemTotal: 100 kB\nMemFree: 40 kB\n").available, 40 * 1024);
    }

    #[test]
    fn diskstats_keeps_whole_disks() {
        let text = fixture("proc/diskstats");
        let disks = diskstats(&text, |n| ["loop0", "mmcblk0", "ram0"].contains(&n) && real_disk(n));
        assert_eq!(disks.len(), 1, "the SD card, not its partitions, RAM disks or loops");
        assert_eq!(disks[0].name, "mmcblk0");
        let line = text.lines().find(|l| l.contains(" mmcblk0 ")).unwrap();
        let f: Vec<u64> = line.split_ascii_whitespace().filter_map(|w| w.parse().ok()).collect();
        // major minor [name] reads merged sectors ...: f[4] is sectors read once the name is gone.
        assert_eq!(disks[0].read, f[4] * 512);
        assert_eq!(disks[0].written, f[8] * 512);
        assert!(!real_disk("zram0") && real_disk("vda"));
    }

    #[test]
    fn net_dev_skips_loopback_and_headers() {
        let nets = net_dev(&fixture("proc/net/dev"));
        let names: Vec<&str> = nets.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, ["eth0", "wlan0"]);
        let wlan = &nets[1];
        assert!(wlan.rx > 0 && wlan.tx > 0);
    }

    #[test]
    fn gpu_stats_from_a_pi_4() {
        let g = gpu_stats(&fixture("sys/class/drm/card0/device/gpu_stats")).unwrap();
        let names: Vec<&str> = g.engines.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["bin", "render", "tfu", "csd", "cache_clean", "cpu"]);
        assert!(g.timestamp > 0);
        assert!(g.engines[1].1 > g.engines[0].1, "render runs longest");
        assert_eq!(gpu_stats("queue\ttimestamp\tjobs\truntime\n"), None);
    }

    #[test]
    fn small_files() {
        assert_eq!(loadavg(&fixture("proc/loadavg")).len(), 3);
        assert_eq!(loadavg("0.22 0.06 0.02 1/222 791\n"), [0.22, 0.06, 0.02]);
        assert_eq!(uptime("6600.45 26101.23\n"), 6600.45);
        assert!(uptime(&fixture("proc/uptime")) > 0.0);
    }

    #[test]
    fn pid_stat_from_a_pi_4() {
        let c = pid_stat(&fixture("proc/505/stat")).unwrap();
        assert_eq!((c.pid, c.comm.as_str(), c.threads), (505, "compositor", 4));
        assert_eq!(c.ticks, 6156 + 1025);
        assert_eq!((c.start, c.rss_pages), (62836, 9253));
        let k = pid_stat(&fixture("proc/2/stat")).unwrap();
        assert_eq!((k.comm.as_str(), k.rss_pages), ("kthreadd", 0));
    }

    #[test]
    fn pid_stat_finds_fields_after_an_awkward_name() {
        let text = "42 (a) b (c) R 1 42 42 0 -1 0 0 0 0 0 7 3 0 0 20 0 2 0 900 1000 12 0";
        let s = pid_stat(text).unwrap();
        assert_eq!((s.comm.as_str(), s.ticks, s.threads, s.start, s.rss_pages), ("a) b (c", 10, 2, 900, 12));
        assert_eq!(pid_stat("garbage"), None);
        assert_eq!(pid_stat("1 (x) S 1"), None, "too short");
    }

    #[test]
    fn names_come_from_the_program_and_apps_by_id() {
        let cmd = std::fs::read(format!("{ROOT}/proc/566/cmdline")).unwrap();
        assert_eq!(process_name("app-host", &cmd), ("app-host".into(), Some("org.idealos.counter".into())));
        let cmd = std::fs::read(format!("{ROOT}/proc/505/cmdline")).unwrap();
        assert_eq!(process_name("compositor", &cmd), ("compositor".into(), None));
        assert_eq!(process_name("kthreadd", b""), ("kthreadd".into(), None));
        // Arguments never become the name; a bad app id is dropped.
        assert_eq!(process_name("sh", b"/bin/sh\0-c\0secret=1\0"), ("sh".into(), None));
        assert_eq!(process_name("app-host", b"app-host\0--app\0../../x y\0"), ("app-host".into(), None));
        assert_eq!(process_name("app-host", b"app-host\0--bundle\0a.js\0"), ("app-host".into(), None));
    }
}
