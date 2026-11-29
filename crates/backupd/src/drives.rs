//! Backup drives: exFAT volumes on USB drives (found and mounted by the `drives`
//! crate, which importd shares), mounted read-write under `/run/idealos/backup`
//! only while backupd reads or writes, so they're safe to unplug the rest of the
//! time. FAT isn't used: it can't hold files of 4 GB or more.

use ::drives::{Access, Fs};
pub use ::drives::{Drives, Mounted, Volume, space};

/// The backup drives plugged in now: exFAT volumes.
pub fn list(drives: &Drives) -> Vec<Volume> {
    drives.list().into_iter().filter(|v| v.fs == Fs::Exfat).collect()
}

/// Mount backup drive `id` to read and write (until the result is dropped).
pub fn mount(drives: &Drives, id: &str) -> Result<Mounted, String> {
    if !list(drives).iter().any(|v| v.dev == id) {
        return Err(format!("no drive {id}"));
    }
    drives.mount(id, Access::ReadWrite)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_directory_stands_in_for_a_drive() {
        let d = Drives::Dir(std::env::temp_dir());
        assert_eq!(list(&d)[0].dev, "dir");
        assert_eq!(mount(&d, "dir").unwrap().path, std::env::temp_dir());
        assert!(mount(&d, "sda1").is_err());
    }
}
