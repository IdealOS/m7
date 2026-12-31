//! A drive's `moxon-backup` folder: writing backups into it, listing and pruning
//! them, and bringing one back. Blocking file work; the service runs it off the
//! bus's thread.
//!
//! Every file is written under a temporary name, synced, then renamed into place,
//! so a drive pulled out mid-copy leaves no half-written backup or blob, only a
//! `.incoming-*` file the next backup clears away. A blob is checked against its
//! name (its SHA-256) as it's copied, both ways, and a backup's documents are all
//! read back before it's kept.
//!
//! A backup is a restore point in a file of its own ([`db::Points::write_file`]).
//! Saved passwords go beside it, in a file of the same name ending `.passwords`: the
//! vault, sealed ([`passwordsd::backup`]).
//! Backups used to be copies of the whole database (`.db`): those are still listed,
//! thinned out and restored, without their mail.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use db::Points;
use db::export::Reader;
use db::points::to_prune;
use db::sha256::Sha256;
use protocol::backup::{BackupInfo, FOLDER, OLD_FOLDER};

use crate::offsite::run::Source;

/// Why a backup-folder operation failed.
#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// No such backup.
    NotFound(String),
    /// Reading or writing failed, or something was damaged.
    Failed(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::NotFound(m) | Error::Failed(m) => f.write_str(m),
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

fn io(path: &Path, e: std::io::Error) -> Error {
    Error::Failed(format!("{}: {e}", path.display()))
}

fn failed(e: db::Error) -> Error {
    Error::Failed(e.to_string())
}

/// Bytes copied so far and the total, as a copy goes.
pub type Progress<'a> = &'a mut dyn FnMut(u64, u64);

/// What one backup did.
#[derive(Debug, Clone, PartialEq)]
pub struct Written {
    pub backup: BackupInfo,
    pub blobs_copied: u64,
    pub bytes_copied: u64,
}

/// The `moxon-backup` folder on a mounted drive, or the `idealos-backup` one of a drive
/// that was set up before the rename.
pub struct BackupSet {
    root: PathBuf,
}

impl BackupSet {
    /// The backup folder on the drive mounted at `mount`, if it has one.
    pub fn open(mount: &Path) -> Option<BackupSet> {
        let root = [FOLDER, OLD_FOLDER].map(|f| mount.join(f)).into_iter().find(|r| r.is_dir())?;
        Some(BackupSet { root })
    }

    /// Make the drive mounted at `mount` a backup drive (harmless if it is one).
    pub fn create(mount: &Path) -> Result<BackupSet> {
        let root = BackupSet::open(mount).map_or_else(|| mount.join(FOLDER), |set| set.root);
        std::fs::create_dir_all(root.join("blobs")).map_err(|e| io(&root, e))?;
        let readme = root.join("README.txt");
        if !readme.exists() {
            let text = "Moxon backups. Each folder named in hex is one device's: its \
                        documents, newest last. blobs/ holds the files they refer to, named by \
                        their SHA-256. Restore from Settings > Backup on any Moxon device.\n";
            std::fs::write(&readme, text).map_err(|e| io(&readme, e))?;
        }
        Ok(BackupSet { root })
    }

    /// Every backup on the drive, of every device, newest first.
    pub fn list(&self, this_device: &str) -> Result<Vec<BackupInfo>> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(&self.root).map_err(|e| io(&self.root, e))? {
            let entry = entry.map_err(|e| io(&self.root, e))?;
            let device = entry.file_name().to_string_lossy().into_owned();
            if !valid_device(&device) || !entry.path().is_dir() {
                continue;
            }
            for file in std::fs::read_dir(entry.path()).map_err(|e| io(&entry.path(), e))? {
                let file = file.map_err(|e| io(&entry.path(), e))?;
                let name = file.file_name().to_string_lossy().into_owned();
                let Some((taken, change_set, _)) = parse_backup(&name) else { continue };
                let bytes = file.metadata().map_err(|e| io(&file.path(), e))?.len();
                out.push(BackupInfo {
                    name: format!("{device}/{name}"),
                    this_device: device == this_device,
                    device: device.clone(),
                    taken,
                    change_set,
                    bytes,
                });
            }
        }
        out.sort_by(|a, b| b.taken.cmp(&a.taken).then(b.name.cmp(&a.name)));
        Ok(out)
    }

    /// Back up `source`, leaving out the document types `left_out`, as of `now`, with the
    /// blobs its documents refer to. Blobs already on the drive aren't copied, and a
    /// backup like the last one isn't written if that's younger than `again`. The
    /// documents go first, under a temporary name, and are renamed into place last, once
    /// their blobs are there.
    pub fn back_up(
        &self,
        source: &Source,
        left_out: &[String],
        now: i64,
        again: i64,
        progress: Progress,
    ) -> Result<Written> {
        let &Source { db, blobs, passwords } = source;
        let scratch = format!(".incoming-{}", uuid::Uuid::now_v7());
        let tmp = self.root.join(&scratch);
        let result = (|| {
            let (device, taken) = Reader::open(db)
                .and_then(|mut r| {
                    r.read(|live| {
                        Ok((device_name(live.peer()?), Points::write_file(&tmp, live, left_out, now)?))
                    })
                })
                .map_err(failed)?;
            sync(&tmp)?;
            forget_cached(&tmp);
            let (points, _) = Points::open_file(&tmp).map_err(failed)?;
            points
                .read(now, None)
                .map_err(|e| Error::Failed(format!("the copy on the drive is damaged: {e}")))?;
            let last = self.list(&device)?.into_iter().find(|b| b.this_device);
            if let Some(last) = last.filter(|b| (0..again).contains(&(now - b.taken)))
                && self.same(&points, now, &last)
                && self.passwords(&last.name)?.as_deref() == passwords
            {
                return Ok(Written { backup: last, blobs_copied: 0, bytes_copied: 0 });
            }
            let dir = self.root.join(&device);
            std::fs::create_dir_all(&dir).map_err(|e| io(&dir, e))?;
            let bytes = std::fs::metadata(&tmp).map_err(|e| io(&tmp, e))?.len();
            let needed = points.blobs(now).map_err(failed)?;
            drop(points);
            let copied = copy_blobs(&needed, blobs, &self.root.join("blobs"), bytes, progress, |_| Ok(()))?;
            check_sample(&needed, blobs, &self.root.join("blobs"), now as usize)?;
            let name = backup_name(now, taken.change_set);
            let target = dir.join(&name);
            if let Some(passwords) = passwords {
                write_checked(&passwords_path(&target), &self.root, passwords)?;
            }
            std::fs::rename(&tmp, &target).map_err(|e| io(&target, e))?;
            let backup = BackupInfo {
                name: format!("{device}/{name}"),
                device,
                this_device: true,
                taken: now,
                change_set: taken.change_set,
                bytes,
            };
            Ok(Written { backup, blobs_copied: copied.0, bytes_copied: bytes + copied.1 })
        })();
        // Renamed away if it was kept.
        let _ = std::fs::remove_file(&tmp);
        result
    }

    /// The sealed password vault in backup `name`, if it has one.
    pub fn passwords(&self, name: &str) -> Result<Option<Vec<u8>>> {
        let path = passwords_path(&self.backup_path(name)?);
        match std::fs::read(&path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(io(&path, e)),
        }
    }

    /// Whether backup `b` holds just what point `taken` of `points` does.
    fn same(&self, points: &Points, taken: i64, b: &BackupInfo) -> bool {
        Points::open_file(&self.root.join(&b.name))
            .and_then(|(old, info)| points.same(taken, &old, info.taken))
            .unwrap_or(false)
    }

    /// Thin out `device`'s backups as of `now`, as restore points are ([`to_prune`]),
    /// then delete the blobs no remaining backup (of any device) needs. Returns how many
    /// backups went. Stray `.incoming-*` files from an interrupted copy go too.
    pub fn prune(&self, device: &str, left_out: &[String], now: i64) -> Result<u64> {
        let mut pruned = 0;
        let own: Vec<BackupInfo> = self.list(device)?.into_iter().filter(|b| b.this_device).collect();
        let old = to_prune(&own.iter().map(|b| b.taken).collect::<Vec<_>>(), now);
        for old in own.iter().filter(|b| old.contains(&b.taken)) {
            let path = self.root.join(&old.name);
            std::fs::remove_file(&path).map_err(|e| io(&path, e))?;
            let passwords = passwords_path(&path);
            if passwords.exists() {
                std::fs::remove_file(&passwords).map_err(|e| io(&passwords, e))?;
            }
            pruned += 1;
        }
        // A vault written just before its backup was cut short has none.
        for entry in std::fs::read_dir(self.root.join(device)).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "passwords")
                && !path.with_extension("docs").exists()
                && !path.with_extension("db").exists()
            {
                std::fs::remove_file(&path).map_err(|e| io(&path, e))?;
            }
        }
        let mut needed = std::collections::HashSet::new();
        for b in self.list(device)? {
            // A backup that can't be read keeps every blob: better too many than one
            // its database needs.
            let path = self.root.join(&b.name);
            let blobs = if whole_database(&b.name) {
                Reader::open(&path)
                    .and_then(|mut r| r.read(|db| db.blobs(left_out)))
                    .map(|l| l.into_iter().map(|(h, _)| h).collect())
            } else {
                Points::open_file(&path).and_then(|(points, info)| points.blobs(info.taken))
            };
            needed.extend(blobs.map_err(|e| Error::Failed(format!("{}: {e}", b.name)))?);
        }
        let dir = self.root.join("blobs");
        for (hash, path) in blob_files(&dir)? {
            if hash.as_ref().is_none_or(|h| !needed.contains(h)) {
                std::fs::remove_file(&path).map_err(|e| io(&path, e))?;
            }
        }
        for entry in std::fs::read_dir(&self.root).map_err(|e| io(&self.root, e))? {
            let path = entry.map_err(|e| io(&self.root, e))?.path();
            if path.is_dir() {
                remove_incoming(&path)?;
            }
        }
        remove_incoming(&self.root)?;
        Ok(pruned)
    }

    /// Bring backup `name` to the device: its blobs into the blob directory `blobs`
    /// (skipping ones it has), checking each, and its documents into the file `to`.
    /// Returns when it was taken. Putting them into the database is dbd's job.
    pub fn fetch(
        &self,
        name: &str,
        left_out: &[String],
        blobs: &Path,
        to: &Path,
        progress: Progress,
    ) -> Result<i64> {
        let path = self.backup_path(name)?;
        let (taken, ..) = name.split_once('/').and_then(|(_, f)| parse_backup(f)).expect("checked");
        if whole_database(name) {
            Reader::open(&path)
                .and_then(|mut r| r.read(|db| Points::write_file(to, db, left_out, taken)))
                .map_err(|e| Error::Failed(format!("{name} can't be read: {e}")))?;
        } else {
            let dir = to.parent().expect("a file in a directory");
            copy(&path, to, dir, None, &mut |_| {})?;
        }
        let (points, info) = Points::open_file(to).map_err(failed)?;
        // Every piece is checked before anything is changed.
        points.read(info.taken, None).map_err(failed)?;
        let needed = points.blobs(info.taken).map_err(failed)?;
        // As dbd stores them: read-only.
        copy_blobs(&needed, &self.root.join("blobs"), blobs, 0, progress, set_read_only)?;
        Ok(info.taken)
    }

    /// The file of backup `name` (`<device>/backup-<ms>-<cs>.db`).
    pub fn backup_path(&self, name: &str) -> Result<PathBuf> {
        let ok = name
            .split_once('/')
            .is_some_and(|(device, file)| valid_device(device) && parse_backup(file).is_some());
        if !ok {
            return Err(Error::NotFound(format!("not a backup name: {name:?}")));
        }
        let path = self.root.join(name);
        if !path.is_file() {
            return Err(Error::NotFound(format!("no backup {name} on the drive")));
        }
        Ok(path)
    }
}

/// How a device's folder is named: its peer id in hex.
pub fn device_name(peer: u64) -> String {
    format!("{peer:016x}")
}

fn valid_device(s: &str) -> bool {
    s.len() == 16 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn backup_name(taken: i64, change_set: i64) -> String {
    format!("backup-{taken}-{change_set}.docs")
}

/// Where the password vault of the backup at `path` is.
fn passwords_path(path: &Path) -> PathBuf {
    path.with_extension("passwords")
}

/// Write `bytes` to `to` through a temporary file in `tmp_dir`, and read them back.
fn write_checked(to: &Path, tmp_dir: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = tmp_dir.join(format!(".incoming-{}", uuid::Uuid::now_v7()));
    let result = (|| {
        std::fs::write(&tmp, bytes).map_err(|e| io(&tmp, e))?;
        sync(&tmp)?;
        forget_cached(&tmp);
        if std::fs::read(&tmp).map_err(|e| io(&tmp, e))? != bytes {
            return Err(Error::Failed("the copy of your passwords on the drive is damaged".into()));
        }
        std::fs::rename(&tmp, to).map_err(|e| io(to, e))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// (taken, change set, whether it's a whole database) from a backup's file name.
fn parse_backup(name: &str) -> Option<(i64, i64, bool)> {
    let (stem, kind) = name.strip_prefix("backup-")?.split_once('.')?;
    let (taken, set) = stem.split_once('-')?;
    let number = |s: &str| s.bytes().all(|b| b.is_ascii_digit()).then(|| s.parse::<i64>().ok())?;
    matches!(kind, "docs" | "db").then_some((number(taken)?, number(set)?, kind == "db"))
}

/// Whether backup `name` is a copy of the whole database.
fn whole_database(name: &str) -> bool {
    name.ends_with(".db")
}

fn valid_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Where blob `hash` is in blob directory `dir`, laid out as dbd lays out its own.
pub fn blob_path(dir: &Path, hash: &str) -> PathBuf {
    dir.join(&hash[..2]).join(&hash[2..])
}

/// Every file in blob directory `dir`, with its hash if it's named like a blob.
fn blob_files(dir: &Path) -> Result<Vec<(Option<String>, PathBuf)>> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else { return Ok(out) };
    for sub in entries {
        let sub = sub.map_err(|e| io(dir, e))?;
        let prefix = sub.file_name().to_string_lossy().into_owned();
        if !sub.path().is_dir() {
            continue;
        }
        for file in std::fs::read_dir(sub.path()).map_err(|e| io(&sub.path(), e))? {
            let file = file.map_err(|e| io(&sub.path(), e))?;
            let hash = format!("{prefix}{}", file.file_name().to_string_lossy());
            out.push((valid_hash(&hash).then_some(hash), file.path()));
        }
    }
    Ok(out)
}

fn remove_incoming(dir: &Path) -> Result<()> {
    for entry in std::fs::read_dir(dir).map_err(|e| io(dir, e))? {
        let entry = entry.map_err(|e| io(dir, e))?;
        if entry.file_name().to_string_lossy().starts_with(".incoming-") {
            std::fs::remove_file(entry.path()).map_err(|e| io(&entry.path(), e))?;
        }
    }
    Ok(())
}

/// Copy those of the blobs `needed` that blob directory `to` doesn't have from `from`,
/// each then given to `done`. `progress` starts from `already` bytes. Returns how many
/// were copied, and their bytes.
fn copy_blobs(
    needed: &[String],
    from: &Path,
    to: &Path,
    already: u64,
    progress: Progress,
    done: fn(&Path) -> Result<()>,
) -> Result<(u64, u64)> {
    let mut missing = Vec::new();
    let mut total = already;
    for hash in needed.iter().filter(|h| valid_hash(h) && !blob_path(to, h).exists()) {
        let source = blob_path(from, hash);
        total += std::fs::metadata(&source)
            .map_err(|_| Error::Failed(format!("blob {hash} is missing: {}", source.display())))?
            .len();
        missing.push((hash, source));
    }
    progress(already, total);
    let mut copied = 0;
    for (hash, source) in &missing {
        let target = blob_path(to, hash);
        copied += copy(source, &target, to, Some(hash), &mut |n| progress(already + copied + n, total))?;
        done(&target)?;
    }
    Ok((missing.len() as u64, copied))
}

/// Copy `from` to `to` through a temporary file in `tmp_dir` (on the same file
/// system), checking the bytes' SHA-256 against `hash` if given. Returns the bytes
/// copied. Blobs go through the top of their blob directory, where dbd (and
/// pruning, on a drive) clears away what a crash leaves.
fn copy(
    from: &Path,
    to: &Path,
    tmp_dir: &Path,
    hash: Option<&str>,
    progress: &mut dyn FnMut(u64),
) -> Result<u64> {
    let dir = to.parent().expect("a file in a directory");
    std::fs::create_dir_all(dir).map_err(|e| io(dir, e))?;
    let tmp = tmp_dir.join(format!(".incoming-{}", uuid::Uuid::now_v7()));
    let result = copy_to(from, &tmp, hash, progress).and_then(|n| {
        std::fs::rename(&tmp, to).map_err(|e| io(to, e))?;
        Ok(n)
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

fn copy_to(from: &Path, tmp: &Path, hash: Option<&str>, progress: &mut dyn FnMut(u64)) -> Result<u64> {
    let mut src = File::open(from).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => Error::Failed(format!("{} is missing", from.display())),
        _ => io(from, e),
    })?;
    let mut dst = File::create(tmp).map_err(|e| io(tmp, e))?;
    let mut hasher = Sha256::default();
    let mut buf = vec![0u8; 1024 * 1024];
    let mut n = 0u64;
    loop {
        let got = src.read(&mut buf).map_err(|e| io(from, e))?;
        if got == 0 {
            break;
        }
        if hash.is_some() {
            hasher.update(&buf[..got]);
        }
        dst.write_all(&buf[..got]).map_err(|e| io(tmp, e))?;
        n += got as u64;
        progress(n);
    }
    dst.sync_all().map_err(|e| io(tmp, e))?;
    if let Some(want) = hash
        && hasher.hex() != want
    {
        return Err(Error::Failed(format!(
            "{} is damaged: its contents don't match its name",
            from.display()
        )));
    }
    Ok(n)
}

/// Blobs read back after a backup, and the most bytes of them.
const SAMPLE: usize = 24;
const SAMPLE_BYTES: u64 = 64 << 20;

/// Read back some of the blobs `needed` from the drive's blob directory `on`, spread out
/// from the `pick`th, so drives that lose data are found out. A damaged one is copied
/// again from `from`, once; if that's no good either, the drive isn't.
fn check_sample(needed: &[String], from: &Path, on: &Path, pick: usize) -> Result<()> {
    let count = needed.len().min(SAMPLE);
    let mut read = 0;
    for i in 0..count {
        let hash = &needed[(pick + i * needed.len() / count) % needed.len()];
        let path = blob_path(on, hash);
        let size = std::fs::metadata(&path).map_or(0, |m| m.len());
        // One at least, however big.
        if !valid_hash(hash) || (read > 0 && read + size > SAMPLE_BYTES) {
            continue;
        }
        read += size;
        if sound(&path, hash) {
            continue;
        }
        log::warn!("backupd: blob {hash} on the drive is damaged; copying it again");
        let _ = std::fs::remove_file(&path);
        copy(&blob_path(from, hash), &path, on, Some(hash), &mut |_| {})?;
        if !sound(&path, hash) {
            let _ = std::fs::remove_file(&path);
            return Err(Error::Failed(
                "the drive doesn't give back what's written to it; use another one".into(),
            ));
        }
    }
    Ok(())
}

/// Whether the drive holds blob `hash` whole at `path`.
fn sound(path: &Path, hash: &str) -> bool {
    forget_cached(path);
    let Ok(mut file) = File::open(path) else { return false };
    let mut hasher = Sha256::default();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        match file.read(&mut buf) {
            Ok(0) => return hasher.hex() == hash,
            Ok(n) => hasher.update(&buf[..n]),
            Err(_) => return false,
        }
    }
}

/// Drop what memory holds of the file (already synced), so reading it asks the drive.
fn forget_cached(path: &Path) {
    #[cfg(target_os = "linux")]
    if let Ok(file) = File::open(path) {
        use std::os::fd::AsRawFd;
        // SAFETY: an advisory call on a descriptor that's open throughout.
        unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
    }
    #[cfg(not(target_os = "linux"))]
    let _ = path;
}

fn sync(path: &Path) -> Result<()> {
    File::options().write(true).open(path).and_then(|f| f.sync_all()).map_err(|e| io(path, e))
}

#[cfg(unix)]
fn set_read_only(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o444)).map_err(|e| io(path, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tmp(PathBuf);

    impl Tmp {
        fn new(name: &str) -> Tmp {
            let p = std::env::temp_dir().join(format!("backupd-set-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Tmp(p)
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A device: a store with one blob per call to `add`, snapshots and blobs.
    struct Device {
        passwords: Option<Vec<u8>>,
        store: db::Store,
        blobs: db::Blobs,
        dir: PathBuf,
    }

    impl Device {
        fn new(dir: PathBuf) -> Device {
            std::fs::create_dir_all(&dir).unwrap();
            Device {
                passwords: None,
                store: db::Store::open(&dir.join("db")).unwrap(),
                blobs: db::Blobs::new(dir.join("blobs")).unwrap(),
                dir,
            }
        }

        /// Store a document holding a new blob of `bytes`; return its hash.
        fn add(&mut self, bytes: &[u8]) -> String {
            let (h, n) = self.blobs.write(&mut &bytes[..], db::blobs::MAX_BLOB_BYTES).unwrap();
            self.store.add_blob(&h, n).unwrap();
            let data = serde_json::json!({"file": {"$blob": h}});
            self.store.create("Note", data.as_object().unwrap(), "t").unwrap();
            h
        }

        fn back_up(&self, set: &BackupSet, now: i64) -> Result<Written> {
            let left_out = ["Thread".to_string()];
            let (db, blobs) = (self.dir.join("db"), self.dir.join("blobs"));
            let source = Source { db: &db, blobs: &blobs, passwords: self.passwords.as_deref() };
            set.back_up(&source, &left_out, now, 1000, &mut |_, _| {})
        }

        fn name(&self) -> String {
            device_name(self.store.peer())
        }
    }

    #[test]
    fn a_drive_from_before_the_rename_goes_on_in_its_folder() {
        let tmp = Tmp::new("renamed");
        let mut d = Device::new(tmp.0.join("device"));
        d.add(b"a picture");
        // A drive set up earlier, with a backup on it.
        let (old, new) = (tmp.0.join("old"), tmp.0.join("new"));
        std::fs::create_dir_all(old.join(OLD_FOLDER)).unwrap();
        d.back_up(&BackupSet::create(&old).unwrap(), NOW).unwrap();
        d.back_up(&BackupSet::open(&old).unwrap(), NOW + DAY).unwrap();
        assert_eq!(BackupSet::open(&old).unwrap().list(&d.name()).unwrap().len(), 2);
        assert!(!old.join(FOLDER).exists(), "it has one folder");

        assert!(BackupSet::open(&new).is_none());
        BackupSet::create(&new).unwrap();
        assert!(new.join(FOLDER).is_dir() && !new.join(OLD_FOLDER).exists());
    }

    const DAY: i64 = db::retention::DAY_MS;
    /// Noon, in late 2026.
    const NOW: i64 = 20_800 * DAY + DAY / 2;

    #[test]
    fn pruning_thins_out_a_devices_backups_and_the_blobs_only_they_need() {
        let tmp = Tmp::new("prune");
        let set = BackupSet::create(&tmp.0.join("drive")).unwrap();
        let mut a = Device::new(tmp.0.join("a"));
        let mut b = Device::new(tmp.0.join("b"));
        // In one backup only, earlier on a day that has a later one.
        let first = a.add(b"only in a's first backup");
        a.back_up(&set, NOW - 5 * DAY).unwrap();
        a.store.delete(&a.store.blob_docs(&first).unwrap()[0], "t").unwrap();
        let later = a.add(b"in a's later backups");
        a.back_up(&set, NOW - 5 * DAY + 5000).unwrap();
        for n in [2000, 1000, 0] {
            a.store.create("Note", &serde_json::Map::new(), "t").unwrap();
            a.back_up(&set, NOW - n).unwrap();
        }
        let shared = b.add(b"in b's backup");
        b.back_up(&set, NOW - 5 * DAY).unwrap();
        // Copies interrupted by unplugging the drive.
        std::fs::write(set.root.join("blobs").join(".incoming-x"), b"half").unwrap();
        std::fs::write(set.root.join(".incoming-y"), b"half").unwrap();

        assert_eq!(set.list(&a.name()).unwrap().len(), 6);
        assert_eq!(set.prune(&a.name(), &[], NOW).unwrap(), 1);
        let left = set.list(&a.name()).unwrap();
        assert_eq!(left.iter().filter(|x| x.this_device).count(), 4);
        assert_eq!(left.iter().filter(|x| !x.this_device).count(), 1, "b's backup isn't a's to prune");
        let drive_blob = |h: &str| blob_path(&set.root.join("blobs"), h).exists();
        assert!(drive_blob(&later) && drive_blob(&shared));
        assert!(!drive_blob(&first), "no kept backup needs it");
        assert!(!set.root.join("blobs/.incoming-x").exists() && !set.root.join(".incoming-y").exists());
    }

    #[test]
    fn a_damaged_blob_fails_the_backup_and_leaves_nothing_behind() {
        let tmp = Tmp::new("damaged");
        let set = BackupSet::create(&tmp.0.join("drive")).unwrap();
        let mut a = Device::new(tmp.0.join("a"));
        let h = a.add(b"good bytes");
        let path = blob_path(&a.dir.join("blobs"), &h);
        set_writable(&path);
        std::fs::write(&path, b"rotten bytes").unwrap();
        let err = a.back_up(&set, NOW).unwrap_err();
        assert!(matches!(&err, Error::Failed(m) if m.contains("damaged")), "{err}");
        assert!(!blob_path(&set.root.join("blobs"), &h).exists());
        assert!(set.list(&a.name()).unwrap().is_empty(), "no backup without its blobs");
        for dir in [set.root.clone(), set.root.join("blobs")] {
            let stray = std::fs::read_dir(dir).unwrap().flatten();
            assert_eq!(stray.filter(|e| e.file_name().to_string_lossy().starts_with('.')).count(), 0);
        }
    }

    #[test]
    fn a_blob_the_drive_has_damaged_is_found_and_copied_again() {
        let tmp = Tmp::new("rot");
        let set = BackupSet::create(&tmp.0.join("drive")).unwrap();
        let mut a = Device::new(tmp.0.join("a"));
        let hashes: Vec<String> = (0..5u8).map(|n| a.add(&[n; 100])).collect();
        a.back_up(&set, NOW).unwrap();
        for h in &hashes {
            let path = blob_path(&set.root.join("blobs"), h);
            let _ = std::fs::remove_file(&path);
            std::fs::write(&path, b"rotten").unwrap();
        }
        a.add(b"something new");
        a.back_up(&set, NOW + DAY).unwrap();
        for h in &hashes {
            assert!(sound(&blob_path(&set.root.join("blobs"), h), h));
        }
        // The device's own copy is damaged too: there's nothing to mend it with.
        for dir in [set.root.join("blobs"), a.dir.join("blobs")] {
            let path = blob_path(&dir, &hashes[0]);
            let _ = std::fs::remove_file(&path);
            std::fs::write(&path, b"rotten").unwrap();
        }
        a.add(b"newer still");
        assert!(a.back_up(&set, NOW + 2 * DAY).is_err());
        assert_eq!(set.list(&a.name()).unwrap().len(), 2, "not counted as a backup");
    }

    #[test]
    fn passwords_go_and_come_back_with_a_backup() {
        let tmp = Tmp::new("passwords");
        let set = BackupSet::create(&tmp.0.join("drive")).unwrap();
        let mut a = Device::new(tmp.0.join("a"));
        a.add(b"a blob");
        let bare = a.back_up(&set, NOW - 2 * DAY).unwrap().backup;
        assert_eq!(set.passwords(&bare.name).unwrap(), None);
        a.passwords = Some(b"sealed".to_vec());
        let first = a.back_up(&set, NOW - 1500).unwrap().backup;
        assert_eq!(set.passwords(&first.name).unwrap().as_deref(), Some(&b"sealed"[..]));
        assert_eq!(a.back_up(&set, NOW - 1000).unwrap().backup, first, "nothing has changed");
        // A saved password alone is worth a backup.
        a.passwords = Some(b"sealed again".to_vec());
        let second = a.back_up(&set, NOW - 900).unwrap().backup;
        assert_ne!(second, first);
        assert_eq!(set.passwords(&second.name).unwrap().as_deref(), Some(&b"sealed again"[..]));
        // Thinned out with their backup.
        let dir = set.root.join(a.name());
        let files = || std::fs::read_dir(&dir).unwrap().count();
        a.passwords = Some(b"and again".to_vec());
        a.back_up(&set, NOW).unwrap();
        // One from a backup cut short.
        std::fs::write(dir.join("backup-5-5.passwords"), b"x").unwrap();
        assert_eq!(files(), 8);
        assert_eq!(set.prune(&a.name(), &[], NOW + 40 * DAY).unwrap(), 2);
        assert!(set.passwords(&first.name).is_err());
        assert_eq!(files(), 4, "two backups, each with its passwords");
    }

    #[test]
    fn a_backup_leaves_mail_out_and_isnt_repeated_at_once() {
        let tmp = Tmp::new("file");
        let set = BackupSet::create(&tmp.0.join("drive")).unwrap();
        let mut a = Device::new(tmp.0.join("a"));
        let h = a.add(b"a blob");
        let thread = serde_json::json!({"threadId": "1", "date": NOW});
        let mail = thread.as_object().unwrap();
        a.store.create("Thread", mail, "t").unwrap();
        let w = a.back_up(&set, NOW).unwrap();
        assert_eq!((w.backup.device.as_str(), w.blobs_copied), (a.name().as_str(), 1));
        // Only mail has changed.
        a.store.create("Thread", mail, "t").unwrap();
        let again = a.back_up(&set, NOW + 500).unwrap();
        assert_eq!((again.backup.name, again.bytes_copied), (w.backup.name.clone(), 0));
        assert_ne!(a.back_up(&set, NOW + 1000).unwrap().backup.name, w.backup.name, "a newer one, in time");

        let b = tmp.0.join("b");
        std::fs::create_dir_all(&b).unwrap();
        let (to, blobs) = (b.join("restore.docs"), b.join("blobs"));
        assert_eq!(set.fetch(&w.backup.name, &[], &blobs, &to, &mut |_, _| {}).unwrap(), NOW);
        let (points, info) = Points::open_file(&to).unwrap();
        assert_eq!((info.taken, info.docs), (NOW, 1));
        assert_eq!(std::fs::read(blob_path(&blobs, &h)).unwrap(), b"a blob");

        // Backups used to be whole databases: they come back the same, without mail.
        let old = format!("{}/backup-{}-7.db", a.name(), NOW - 1);
        let path = set.root.join(&old);
        a.store.connection().execute("VACUUM INTO ?1", [path.to_str().unwrap()]).unwrap();
        let (to, left_out) = (b.join("old.docs"), ["Thread".to_string()]);
        assert_eq!(set.fetch(&old, &left_out, &blobs, &to, &mut |_, _| {}).unwrap(), NOW - 1);
        assert!(Points::open_file(&to).unwrap().0.same(NOW - 1, &points, NOW).unwrap());
        set.prune(&a.name(), &left_out, NOW + 1000).unwrap();
    }

    fn set_writable(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
}
