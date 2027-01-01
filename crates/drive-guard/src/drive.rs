//! Reading the drive that `/` and `/data` are on.

use std::fs::File;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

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
    pub usb: bool,
}

impl Source {
    /// Open it, and see that it can be checked.
    pub fn open() -> Result<Source, String> {
        let (mut partitions, mut folders, mut seen, mut usb) = (Vec::new(), Vec::new(), Vec::new(), false);
        for mount in MOUNTS {
            let Ok(folder) = File::open(mount) else { continue };
            let dev = folder.metadata().map_err(|e| format!("{mount}: {e}"))?.dev();
            let sys = format!("/sys/dev/block/{}:{}", libc::major(dev), libc::minor(dev));
            // Not on a drive, or the same partition again.
            if seen.contains(&dev) || !std::path::Path::new(&sys).exists() {
                continue;
            }
            seen.push(dev);
            let about =
                std::fs::read_to_string(format!("{sys}/uevent")).map_err(|e| format!("{sys}: {e}"))?;
            let name =
                about.lines().find_map(|l| l.strip_prefix("DEVNAME=")).ok_or("a drive with no name")?;
            usb |= std::fs::canonicalize(&sys).is_ok_and(|p| p.to_string_lossy().contains("/usb"));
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
        let source = Source { partitions, folders, usb };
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
    fn only_errors_of_the_drive_count() {
        assert!([libc::EIO, libc::ENODEV, libc::EROFS].map(Some).into_iter().all(is_loss));
        assert!(
            [Some(libc::ENOMEM), Some(libc::EINVAL), Some(libc::EINTR), None]
                .into_iter()
                .all(|e| !is_loss(e))
        );
    }
}
