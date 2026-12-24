//! USB drives: finding the volumes on them and mounting them, for backupd (which
//! keeps backups on exFAT drives) and importd (which imports files from FAT and
//! exFAT drives, read-only).
//!
//! On the device, a volume is a block device (a USB stick's partition, or a whole
//! unpartitioned stick) whose first sector is a FAT12/16/32 or exFAT boot sector,
//! that nothing else has mounted, on a disk the system doesn't run from (the Pi's
//! own boot partition is FAT, and unmounted). A volume is mounted under `mounts`
//! only while it's used, so it's safe to unplug the rest of the time. For
//! development and tests a plain directory stands in for one drive, `dir`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The file system on a volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fs {
    Exfat,
    /// FAT12, FAT16 or FAT32: most USB sticks and memory cards.
    Fat,
}

impl Fs {
    /// The kernel's name for it.
    pub fn kernel_name(self) -> &'static str {
        match self {
            Fs::Exfat => "exfat",
            Fs::Fat => "vfat",
        }
    }
}

/// A volume that's plugged in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Volume {
    /// The block device's name: `sda1`, `vdb` (or `dir`).
    pub dev: String,
    pub fs: Fs,
    /// The volume serial number, as Windows shows it: `1A2B-3C4D`. It's kept from
    /// one plug-in to the next, unlike `dev`.
    pub serial: String,
    /// The volume's name, if its boot sector holds one (FAT does; exFAT keeps it
    /// elsewhere).
    pub label: Option<String>,
    pub bytes: u64,
}

/// What a volume's first sector says it holds: its file system, serial number
/// and label. `None` if it isn't FAT or exFAT.
pub fn identify(sector: &[u8]) -> Option<(Fs, String, Option<String>)> {
    if sector.len() < 512 || sector[510..512] != [0x55, 0xAA] {
        return None;
    }
    let u32_at = |at: usize| u32::from_le_bytes([sector[at], sector[at + 1], sector[at + 2], sector[at + 3]]);
    if &sector[3..11] == b"EXFAT   " {
        return Some((Fs::Exfat, serial(u32_at(100)), None));
    }
    // FAT32 keeps its extended boot record further in than FAT12/16. Either holds
    // a serial and label only if its signature (0x29, or 0x28 for just a serial)
    // says so.
    let (signature, at) = if &sector[82..90] == b"FAT32   " {
        (66, 67)
    } else if sector[54..57] == *b"FAT" {
        (38, 39)
    } else {
        return None;
    };
    if !matches!(sector[signature], 0x28 | 0x29) {
        return Some((Fs::Fat, serial(0), None));
    }
    let label = (sector[signature] == 0x29).then(|| label(&sector[at + 4..at + 15])).flatten();
    Some((Fs::Fat, serial(u32_at(at)), label))
}

fn serial(n: u32) -> String {
    format!("{:04X}-{:04X}", n >> 16, n & 0xFFFF)
}

/// A boot sector's 11-byte label, unless it's blank or FAT's placeholder.
fn label(bytes: &[u8]) -> Option<String> {
    let text: String =
        bytes.iter().map(|&b| if (0x20..0x7F).contains(&b) { b as char } else { '?' }).collect();
    let text = text.trim_end();
    (!text.is_empty() && text != "NO NAME").then(|| text.to_owned())
}

/// Whether a volume is mounted to be read, or to be written too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    ReadOnly,
    ReadWrite,
}

/// Where to look for drives.
#[derive(Debug, Clone)]
pub enum Drives {
    /// Block devices, mounted under `mounts`.
    Block { mounts: PathBuf },
    /// A directory standing in for one exFAT drive, `dir`: unplugged while it's missing.
    Dir(PathBuf),
}

/// A mounted volume, unmounted when dropped.
#[derive(Debug)]
pub struct Mounted {
    pub path: PathBuf,
    unmount: bool,
}

impl Drop for Mounted {
    fn drop(&mut self) {
        if self.unmount {
            sys::unmount(&self.path);
            let _ = std::fs::remove_dir(&self.path);
        }
    }
}

/// Numbers mount points, so one volume can be mounted twice at once (browsed while
/// it's imported from, say).
static MOUNTS: AtomicU64 = AtomicU64::new(0);

impl Drives {
    /// Unmount what a previous run left mounted (it stopped mid-copy).
    pub fn release_stale(&self) {
        if let Drives::Block { mounts } = self {
            let table = std::fs::read_to_string("/proc/mounts").unwrap_or_default();
            for target in table.lines().filter_map(|l| l.split(' ').nth(1)) {
                if Path::new(target).starts_with(mounts) {
                    sys::unmount(Path::new(target));
                    let _ = std::fs::remove_dir(target);
                }
            }
        }
    }

    /// The volumes plugged in now, by device name.
    pub fn list(&self) -> Vec<Volume> {
        match self {
            Drives::Block { mounts } => sys::volumes(mounts),
            Drives::Dir(path) if !path.exists() => Vec::new(),
            Drives::Dir(path) => vec![Volume {
                dev: "dir".into(),
                fs: Fs::Exfat,
                serial: "0000-0000".into(),
                label: None,
                bytes: space(path).map_or(0, |(total, _)| total),
            }],
        }
    }

    /// Mount volume `dev` (until the result is dropped).
    pub fn mount(&self, dev: &str, access: Access) -> Result<Mounted, String> {
        match self {
            Drives::Dir(path) if dev == "dir" => Ok(Mounted { path: path.clone(), unmount: false }),
            Drives::Dir(_) => Err(format!("no drive {dev}")),
            Drives::Block { mounts } => {
                let Some(volume) = sys::volumes(mounts).into_iter().find(|v| v.dev == dev) else {
                    return Err(format!("no drive {dev}"));
                };
                let path = mounts.join(format!("{dev}-{}", MOUNTS.fetch_add(1, Ordering::Relaxed)));
                std::fs::create_dir_all(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                if let Err(e) = sys::mount(&volume, &path, access) {
                    let _ = std::fs::remove_dir(&path);
                    return Err(e);
                }
                Ok(Mounted { path, unmount: true })
            }
        }
    }
}

/// (total, free) bytes of the file system holding `path`.
pub fn space(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid C string and `st` a valid statvfs to fill.
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let block = st.f_frsize as u64;
    Some((st.f_blocks as u64 * block, st.f_bavail as u64 * block))
}

/// The mount options (besides the flags) for `fs`: names in UTF-8, and on FAT
/// short names shown as they're stored rather than in capitals.
pub fn options(fs: Fs) -> &'static str {
    match fs {
        Fs::Exfat => "iocharset=utf8",
        Fs::Fat => "utf8,shortname=mixed",
    }
}

#[cfg(target_os = "linux")]
mod sys {
    use std::collections::HashSet;
    use std::io::Read;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;

    use super::{Access, Volume, identify, options};

    /// The disk a block device is on: itself, or its parent if it's a partition.
    fn disk_of(id: &str) -> String {
        let sys = Path::new("/sys/class/block").join(id);
        if sys.join("partition").exists()
            && let Ok(real) = std::fs::canonicalize(&sys)
            && let Some(parent) = real.parent().and_then(|p| p.file_name())
        {
            return parent.to_string_lossy().into_owned();
        }
        id.to_owned()
    }

    /// FAT and exFAT volumes nothing else has mounted (our own mounts under
    /// `mounts` don't count), on disks the system doesn't run from.
    pub fn volumes(mounts: &Path) -> Vec<Volume> {
        let table = std::fs::read_to_string("/proc/mounts").unwrap_or_default();
        let theirs: HashSet<&str> = table
            .lines()
            .filter_map(|l| {
                let mut f = l.split(' ');
                let (dev, target) = (f.next()?, f.next()?);
                (!Path::new(target).starts_with(mounts)).then_some(dev.strip_prefix("/dev/")?)
            })
            .collect();
        let Ok(entries) = std::fs::read_dir("/sys/class/block") else { return Vec::new() };
        let ids: Vec<String> =
            entries.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        // The root file system shows as /dev/root, so find its disk by number.
        let root = std::fs::metadata("/").map(|m| m.dev()).ok();
        let root = root.map(|d| format!("{}:{}", libc::major(d), libc::minor(d)));
        let mut system: HashSet<String> = ids
            .iter()
            .filter(|id| {
                theirs.contains(id.as_str())
                    || root.as_deref().is_some_and(|r| {
                        std::fs::read_to_string(Path::new("/sys/class/block").join(id).join("dev"))
                            .is_ok_and(|d| d.trim() == r)
                    })
            })
            .map(|id| disk_of(id))
            .collect();
        system.retain(|d| !d.is_empty());
        let mut out = Vec::new();
        for id in ids {
            if ["loop", "ram", "zram", "dm-"].iter().any(|p| id.starts_with(p))
                || system.contains(&disk_of(&id))
            {
                continue;
            }
            let mut sector = [0u8; 512];
            let read = std::fs::File::open(format!("/dev/{id}")).and_then(|mut f| f.read_exact(&mut sector));
            let Some((fs, serial, label)) = read.ok().and_then(|_| identify(&sector)) else { continue };
            let sectors: u64 = std::fs::read_to_string(Path::new("/sys/class/block").join(&id).join("size"))
                .ok()
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(0);
            out.push(Volume { dev: id, fs, serial, label, bytes: sectors * 512 });
        }
        out.sort_by(|a, b| a.dev.cmp(&b.dev));
        out
    }

    pub fn mount(volume: &Volume, at: &Path, access: Access) -> Result<(), String> {
        let dev = std::ffi::CString::new(format!("/dev/{}", volume.dev)).map_err(|e| e.to_string())?;
        let target = std::ffi::CString::new(at.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        let fstype = std::ffi::CString::new(volume.fs.kernel_name()).map_err(|e| e.to_string())?;
        let data = std::ffi::CString::new(options(volume.fs)).map_err(|e| e.to_string())?;
        let mut flags = libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC | libc::MS_NOATIME;
        if access == Access::ReadOnly {
            flags |= libc::MS_RDONLY;
        }
        // SAFETY: valid C strings, and mount data the file system reads as text.
        let r = unsafe {
            libc::mount(dev.as_ptr(), target.as_ptr(), fstype.as_ptr(), flags, data.as_ptr().cast())
        };
        if r != 0 {
            return Err(format!("mounting {}: {}", volume.dev, std::io::Error::last_os_error()));
        }
        Ok(())
    }

    pub fn unmount(at: &Path) {
        let Ok(target) = std::ffi::CString::new(at.as_os_str().as_bytes()) else { return };
        // SAFETY: a valid C string. Unmounting writes back everything cached; if
        // something still has a file open, detach instead, and the kernel finishes
        // once it's closed.
        if unsafe { libc::umount2(target.as_ptr(), 0) } != 0 {
            let e = std::io::Error::last_os_error();
            if e.raw_os_error() == Some(libc::EBUSY)
                && unsafe { libc::umount2(target.as_ptr(), libc::MNT_DETACH) } == 0
            {
                return;
            }
            log::warn!("drives: unmounting {}: {e}", at.display());
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod sys {
    use std::path::Path;

    use super::{Access, Volume};

    pub fn volumes(_mounts: &Path) -> Vec<Volume> {
        Vec::new()
    }

    pub fn mount(volume: &Volume, _at: &Path, _access: Access) -> Result<(), String> {
        Err(format!("mounting {}: drives are only mounted on Linux", volume.dev))
    }

    pub fn unmount(_at: &Path) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boot_sector() -> [u8; 512] {
        let mut s = [0u8; 512];
        s[510] = 0x55;
        s[511] = 0xAA;
        s
    }

    #[test]
    fn exfat_is_known_by_its_boot_sector() {
        let mut s = boot_sector();
        s[3..11].copy_from_slice(b"EXFAT   ");
        s[100..104].copy_from_slice(&0x1A2B_3C4Du32.to_le_bytes());
        assert_eq!(identify(&s), Some((Fs::Exfat, "1A2B-3C4D".into(), None)));
    }

    #[test]
    fn fat32_has_its_serial_and_label() {
        let mut s = boot_sector();
        s[82..90].copy_from_slice(b"FAT32   ");
        s[66] = 0x29;
        s[67..71].copy_from_slice(&0x0000_00FFu32.to_le_bytes());
        s[71..82].copy_from_slice(b"PHOTOS     ");
        assert_eq!(identify(&s), Some((Fs::Fat, "0000-00FF".into(), Some("PHOTOS".into()))));
        s[71..82].copy_from_slice(b"NO NAME    ");
        assert_eq!(identify(&s).unwrap().2, None);
        // 0x28: a serial, but no label.
        s[66] = 0x28;
        assert_eq!(identify(&s), Some((Fs::Fat, "0000-00FF".into(), None)));
    }

    #[test]
    fn fat16_keeps_them_nearer_the_start() {
        let mut s = boot_sector();
        s[54..62].copy_from_slice(b"FAT16   ");
        s[38] = 0x29;
        s[39..43].copy_from_slice(&0xBEEF_0001u32.to_le_bytes());
        s[43..54].copy_from_slice(b"CAM\xE9RA     ");
        assert_eq!(identify(&s), Some((Fs::Fat, "BEEF-0001".into(), Some("CAM?RA".into()))));
    }

    #[test]
    fn other_sectors_are_not_volumes() {
        let mut s = boot_sector();
        s[3..11].copy_from_slice(b"NTFS    ");
        assert_eq!(identify(&s), None);
        // A partition table (an MBR) has the signature but no file system.
        assert_eq!(identify(&boot_sector()), None);
        let mut unsigned = [0u8; 512];
        unsigned[3..11].copy_from_slice(b"EXFAT   ");
        assert_eq!(identify(&unsigned), None);
        assert_eq!(identify(&[0u8; 4]), None);
    }

    #[test]
    fn a_directory_stands_in_for_a_drive() {
        let d = Drives::Dir(std::env::temp_dir());
        let list = d.list();
        assert_eq!((list[0].dev.as_str(), list[0].fs), ("dir", Fs::Exfat));
        assert_eq!(d.mount("dir", Access::ReadOnly).unwrap().path, std::env::temp_dir());
        assert!(d.mount("sda1", Access::ReadWrite).is_err());
    }
}
