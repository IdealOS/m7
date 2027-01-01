//! Reading the drive that `/` and `/data` are on.

use std::fs::File;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use crate::facts::Port;
use crate::watch::Drive;

/// The size and alignment direct reads take on any drive.
const BLOCK: usize = 4096;
/// How long after one read the next begins.
const BETWEEN: Duration = Duration::from_millis(300);
/// What's mounted that Moxon can't do without.
const MOUNTS: [&str; 2] = ["/", "/data"];

#[repr(align(4096))]
struct Block([u8; BLOCK]);

/// The drive, opened while it was there.
pub struct Source {
    /// The partitions, past the kernel's cache, and where each is in /dev.
    partitions: Vec<(File, String)>,
    /// The top folder of what's mounted from each.
    folders: Vec<File>,
    /// Where it's plugged in, if it's a USB drive.
    pub port: Option<Port>,
}

impl Source {
    /// Open it, and see that it can be checked.
    pub fn open() -> Result<Source, String> {
        let (mut partitions, mut folders, mut seen, mut port) = (Vec::new(), Vec::new(), Vec::new(), None);
        for mount in MOUNTS {
            let Ok(folder) = File::open(mount) else { continue };
            let dev = folder.metadata().map_err(|e| format!("{mount}: {e}"))?.dev();
            let sys = format!("/sys/dev/block/{}:{}", libc::major(dev), libc::minor(dev));
            // Not on a drive, or the same partition again.
            if seen.contains(&dev) || !Path::new(&sys).exists() {
                continue;
            }
            seen.push(dev);
            let about =
                std::fs::read_to_string(format!("{sys}/uevent")).map_err(|e| format!("{sys}: {e}"))?;
            let name =
                about.lines().find_map(|l| l.strip_prefix("DEVNAME=")).ok_or("a drive with no name")?;
            port = port.or_else(|| find_port(&std::fs::canonicalize(&sys).ok()?));
            let path = format!("/dev/{name}");
            let partition = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECT)
                .open(&path)
                .map_err(|e| format!("{path}: {e}"))?;
            partitions.push((partition, path));
            folders.push(folder);
        }
        if partitions.is_empty() {
            return Err("Moxon isn't on a drive".into());
        }
        let source = Source { partitions, folders, port };
        match source.look() {
            Drive::Fine => Ok(source),
            other => Err(format!("the drive can't be checked: it's {other:?} already")),
        }
    }

    /// Read it now, however long that takes.
    fn look(&self) -> Drive {
        // Many USB drives call themselves removable. When one says it was reset, as it does
        // after a sleep, the kernel takes that for another disc in a drive, and refuses to
        // read or write until the next time it's opened. Nobody may do that: what's mounted
        // is open already. So this does, before anything else.
        for (_, path) in &self.partitions {
            drop(File::open(path));
        }
        if self.partitions.iter().any(|(p, _)| !read(p.as_raw_fd())) {
            return Drive::Gone;
        }
        // Writes nothing of ours. The kernel answers with an error if it has given up on
        // the file system, which a read of what it has in memory wouldn't show.
        let works = |f: &File| {
            // SAFETY: fsync on a file this holds open.
            let r = unsafe { libc::fsync(f.as_raw_fd()) };
            r == 0 || !is_loss(std::io::Error::last_os_error().raw_os_error())
        };
        if self.folders.iter().all(works) { Drive::Fine } else { Drive::Broken }
    }

    /// Read it over and over on a thread of its own, and send how each went.
    pub fn watch(self) -> Result<Receiver<Drive>, String> {
        let (send, answers) = channel();
        let each = move || {
            while send.send(self.look()).is_ok() {
                std::thread::sleep(BETWEEN);
            }
        };
        std::thread::Builder::new().spawn(each).map_err(|e| format!("a thread to read with: {e}"))?;
        Ok(answers)
    }
}

/// The USB port that the disk at `disk` in /sys is plugged in to: the nearest folder above
/// it that's a USB device.
fn find_port(disk: &Path) -> Option<Port> {
    let device = disk.ancestors().find(|d| d.join("idVendor").exists())?;
    let word = |file: &str| std::fs::read_to_string(device.join(file)).unwrap_or_default().trim().to_owned();
    let name = device.file_name()?.to_str()?.to_owned();
    // The hub's folder for the port links to its other name's: usb2-port1 to usb1-port1.
    // Behind another hub it's 2-1-port4, for 2-1.4.
    let other = std::fs::read_link(device.join("port/peer")).ok().and_then(|p| {
        let peer = p.file_name()?.to_str()?;
        let (hub, number) = peer.split_once("-port")?;
        Some(hub.strip_prefix("usb").map_or(format!("{hub}.{number}"), |bus| format!("{bus}-{number}")))
    });
    Some(Port {
        name,
        other,
        kind: format!("idVendor={}, idProduct={}", word("idVendor"), word("idProduct")),
    })
}

fn read(fd: RawFd) -> bool {
    let mut block = Block([0; BLOCK]);
    // SAFETY: reads at most the block's size into it, and it's aligned as O_DIRECT asks.
    let n = unsafe { libc::pread(fd, block.0.as_mut_ptr().cast(), BLOCK, 0) };
    n > 0 || (n < 0 && !is_loss(std::io::Error::last_os_error().raw_os_error()))
}

/// Whether an error says the drive or what's on it is lost. Anything else, such as no
/// memory to read with, says nothing about the drive, and mustn't stop the computer.
fn is_loss(error: Option<i32>) -> bool {
    use libc::{EIO, ENODATA, ENODEV, ENOLINK, ENOMEDIUM, ENXIO, EREMOTEIO, EROFS, ESHUTDOWN, ETIMEDOUT};
    let losses = [EIO, ENODATA, ENODEV, ENOLINK, ENOMEDIUM, ENXIO, EREMOTEIO, EROFS, ESHUTDOWN, ETIMEDOUT];
    error.is_some_and(|e| losses.contains(&e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_port_a_disk_is_plugged_in_to() {
        let root = std::env::temp_dir().join(format!("drive-guard-port-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (device, hub) = (root.join("usb2/2-1"), root.join("usb2/2-0:1.0/usb2-port1"));
        let disk = device.join("2-1:1.0/host2/target2:0:0/2:0:0:0/block/sda/sda3");
        for d in [&hub, &disk] {
            std::fs::create_dir_all(d).unwrap();
        }
        for (d, file, says) in [
            (&root.join("usb2"), "idVendor", "1d6b"),
            (&device, "idVendor", "0abc"),
            (&device, "idProduct", "1234"),
        ] {
            std::fs::write(d.join(file), format!("{says}\n")).unwrap();
        }
        let link = |to: &str, at: std::path::PathBuf| std::os::unix::fs::symlink(to, at).unwrap();
        link("../2-0:1.0/usb2-port1", device.join("port"));
        link("../../../usb1/1-0:1.0/usb1-port1", hub.join("peer"));
        let port = find_port(&disk).unwrap();
        assert_eq!((&*port.name, port.other.as_deref()), ("2-1", Some("1-1")));
        assert_eq!(port.kind, "idVendor=0abc, idProduct=1234");
        assert!(find_port(&root.join("ata1/block/sda")).is_none(), "a drive inside");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn only_errors_of_the_drive_count() {
        assert!([libc::EIO, libc::ENODEV, libc::EROFS].map(Some).into_iter().all(is_loss));
        assert!(
            [Some(libc::ENOMEM), Some(libc::EINVAL), Some(libc::EINTR), None]
                .into_iter()
                .all(|e| !is_loss(e))
        );
    }
}
