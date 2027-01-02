//! The `backup` service: backs the database and its blobs up to a USB drive, and
//! restores them (see [`protocol::backup`] for the methods and the drive's layout).
//!
//! A backup is the documents, but for mail, in a file of its own, and the blobs they
//! refer to ([`set`]). backupd reads both straight from dbd's directory, the database
//! through a read-only connection beside dbd's. Restoring copies the blobs back into
//! dbd's blob directory and the file into its restore points directory, and asks dbd
//! to go back to it.
//!
//! It looks for drives every [`POLL`] ([`drives`]). When a backup drive appears it
//! backs up if this device's newest backup there is over [`ON_PLUG_IN`] old, and
//! again whenever one is over [`EVERY`] old while it stays plugged in. One backup or
//! restore runs at a time; `watch` streams the status as it changes, progress
//! included.
//!
//! It also backs up offsite ([`offsite`], #144), to a backup server set up with
//! `offsite_setup`: daily while [`Config::automatic`], and on `offsite_back_up`. An
//! offsite backup runs beside a USB one; one offsite backup runs at a time.
//!
//! Some of each backup is read back once it's written. The newest server backup is
//! restored weekly as a test, and [`health`] says when a place's backups need the
//! person: overdue, or not coming back whole.
//!
//! Through the same server and vault it syncs documents with the vault's other
//! devices ([`offsite::sync`], #150): every [`SYNC_EVERY`] while sync is on
//! (`sync_settings`), and on `sync_now`. Which types sync is dbd's to keep; the
//! switch and the server cursor are kept here, beside the offsite record.

pub mod drives;
pub mod health;
pub mod incoming;
pub mod offsite;
pub mod set;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bus_client::{Client, Incoming, activity};
use protocol::BusError;
use protocol::backup::{
    BackedUp, BackupStatus, BackupsResult, Busy, ComputersKey, Doing, Drive, DriveParams, GoBackToParams,
    OffsiteBackedUp, OffsiteCheckCodeParams, OffsiteSetUp, OffsiteSettingsParams, OffsiteSetupParams,
    OffsiteStatus, OffsiteTestParams, OffsiteTested, PasswordsBack, RestoreBackupParams, SERVICE, SyncRun,
    SyncSettingsParams, SyncStatus, WentBack, code, method,
};
use protocol::bus::{Sender, code as bus_code};
use protocol::db::{self, StatsResult};
use protocol::passwords::{self, RestoredVault};
use protocol::progress::Progress;
use protocol::secrets;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::Notify;

use bus_client::service::{error, is_up, parse, to_value, wait_for_service};
use drives::Drives;
use health::Kept;
use offsite::restore::{Check, Files};
use set::BackupSet;

/// How often backupd looks for drives.
pub const POLL: Duration = Duration::from_secs(5);
/// A backup drive just plugged in gets a backup if the newest is older than this.
pub const ON_PLUG_IN: Duration = Duration::from_secs(60 * 60);
/// While it stays plugged in, a backup drive gets one whenever the newest is older.
pub const EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// How often sync runs while it's on.
pub const SYNC_EVERY: Duration = Duration::from_secs(60);
/// After an automatic test that couldn't be finished, how long until the next try, which
/// carries on from there.
/// How long after failing to have the server remove erased files it's tried again.
const REMOVING_AGAIN: Duration = Duration::from_secs(3600);
const TEST_RETRY: Duration = Duration::from_secs(60 * 60);
/// How long dbd gets to put every document back.
const DB_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// What backupd needs to know.
#[derive(Debug, Clone)]
pub struct Config {
    /// Where dbd keeps its database (see [`::db::file_in`]), blobs (`blobs/`) and
    /// restore points (`points/`): `/data/db` on the device.
    pub db_dir: PathBuf,
    pub drives: Drives,
    /// Back up on its own when a backup drive is plugged in, and daily (to the drive
    /// and offsite).
    pub automatic: bool,
    /// Where backupd keeps its own files: the record of offsite uploads
    /// (`offsite.db`). `/data/backup` on the device.
    pub state_dir: PathBuf,
    /// passwordsd's directory, whose vault is backed up as it is, sealed:
    /// `/data/passwords` on the device.
    pub passwords_dir: PathBuf,
    /// How hard the recovery code's key file is to open: [`backup_crypto::KdfParams::DEFAULT`]
    /// (about a second on a Pi 4) but in tests.
    pub kdf: backup_crypto::KdfParams,
    /// Let offsite backup use a plain `http://` server: tests only.
    pub allow_http: bool,
}

impl Config {
    /// The database's file, by whichever name it has.
    fn db_file(&self) -> Result<PathBuf, BusError> {
        ::db::file_in(&self.db_dir).map_err(|e| error(code::FAILED, format!("finding the database: {e}")))
    }
}

/// The setting the recovery code's reset key (its public half) is kept in.
const RESET_KEY: &str = "reset_key";

/// The shared state: what `status` answers.
#[derive(Default)]
struct State {
    status: BackupStatus,
    /// This device's name for backups, once dbd has said.
    device: Option<String>,
    /// Drives plugged in at the last look: those that were there already don't
    /// count as just plugged in.
    seen: HashMap<String, u64>,
    /// The change set of `status.went_back`, for undoing it.
    went_back_set: Option<i64>,
    /// When the last automatic offsite backup started: another waits [`offsite::RETRY`].
    offsite_started: Option<std::time::Instant>,
    /// The same for a test, which waits [`TEST_RETRY`].
    test_started: Option<std::time::Instant>,
    /// Drives whose last backup failed, and when: another waits [`offsite::RETRY`].
    drive_failed: HashMap<String, std::time::Instant>,
    /// What's remembered of USB drives and the server, once used.
    drive: Option<Kept>,
    server: Option<Kept>,
}

struct Service {
    bus: Client,
    config: Config,
    state: Mutex<State>,
    /// When backupd started.
    started: std::time::Instant,
    changed: Notify,
    /// Held while a drive is mounted: a drive can't be mounted twice at once.
    drive_lock: tokio::sync::Mutex<()>,
    /// Held while offsite backup is set up or backing up.
    offsite_lock: tokio::sync::Mutex<()>,
    /// Stops the test under way, if it's one that can carry on later.
    test_stop: Mutex<Option<Arc<AtomicBool>>>,
    /// Held during a sync round.
    sync_lock: tokio::sync::Mutex<()>,
    /// Held while files sent from another computer are imported.
    incoming_lock: tokio::sync::Mutex<()>,
}

impl From<offsite::Error> for BusError {
    fn from(e: offsite::Error) -> BusError {
        let c = match &e {
            offsite::Error::Network(_) => code::UNREACHABLE,
            offsite::Error::Refused(_) => code::REFUSED,
            offsite::Error::Full(_) => code::FULL,
            offsite::Error::Server(_) | offsite::Error::Damaged { .. } | offsite::Error::Local(_) => {
                code::FAILED
            }
        };
        error(c, e.to_string())
    }
}

impl From<set::Error> for BusError {
    fn from(e: set::Error) -> BusError {
        match e {
            set::Error::NotFound(m) => error(code::NOT_FOUND, m),
            set::Error::Failed(m) => error(code::FAILED, m),
        }
    }
}

impl Service {
    /// Run `f` on a blocking thread while holding the drive lock.
    async fn with_drive<T: Send + 'static>(
        self: &Arc<Self>,
        f: impl FnOnce(&Service) -> Result<T, BusError> + Send + 'static,
    ) -> Result<T, BusError> {
        let _held = self.drive_lock.lock().await;
        let this = self.clone();
        tokio::task::spawn_blocking(move || f(&this)).await.map_err(|e| error(code::FAILED, e.to_string()))?
    }

    fn status(&self) -> BackupStatus {
        let s = self.state.lock().expect("state lock");
        let mut status = s.status.clone();
        let (drive, server) = (s.drive.as_ref(), s.server.as_ref());
        status.places = health::places(drive, server, &status.offsite, now_ms(), self.started.elapsed());
        status
    }

    /// Change what's remembered of USB drives or the server, here and on disk.
    async fn remember(
        &self,
        key: &'static str,
        of: fn(&mut State) -> &mut Option<Kept>,
        f: impl FnOnce(&mut Option<Kept>),
    ) {
        let (before, after) = {
            let mut s = self.state.lock().expect("state lock");
            let kept = of(&mut s);
            let before = *kept;
            f(kept);
            (before, *kept)
        };
        if before == after {
            return;
        }
        self.changed.notify_one();
        let path = self.offsite_record();
        let saved = Self::blocking(move || Ok(offsite::state::State::open(&path)?.set_setting(key, &after)?));
        if let Err(e) = saved.await {
            log::error!("backupd: remembering how the backups are: {}", e.message);
        }
    }

    /// Note the newest backup on any drive plugged in, so it's known once it's gone.
    async fn note_drives(&self) {
        let used: Vec<Option<i64>> = self
            .state
            .lock()
            .expect("state lock")
            .status
            .drives
            .iter()
            .filter(|d| d.set_up)
            .map(|d| d.last.as_ref().map(|b| b.taken))
            .collect();
        if used.is_empty() {
            return;
        }
        let newest = used.into_iter().flatten().max();
        self.remember(
            "drive_kept",
            |s| &mut s.drive,
            |k| {
                let k = k.get_or_insert(Kept { since: now_ms(), ..Kept::default() });
                k.good = k.good.max(newest);
            },
        )
        .await;
    }

    fn update(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.state.lock().expect("state lock"));
        self.changed.notify_one();
    }

    /// This device's name for backups, asking dbd the first time.
    async fn device(&self) -> Result<String, BusError> {
        if let Some(d) = self.state.lock().expect("state lock").device.clone() {
            return Ok(d);
        }
        let stats: StatsResult = call(&self.bus, db::method::STATS, json!({}), None).await?;
        self.update(|s| s.device = Some(stats.device.clone()));
        Ok(stats.device)
    }

    /// Look at the drives plugged in: mount each new one long enough to see whether
    /// it's a backup drive and what's on it. Returns the backup drives that just
    /// appeared.
    async fn look(self: &Arc<Self>) -> Vec<String> {
        let found = drives::list(&self.config.drives);
        let device = self.device().await.unwrap_or_default();
        let (known, previously): (HashMap<String, Drive>, HashMap<String, u64>) = {
            let s = self.state.lock().expect("state lock");
            (s.status.drives.iter().map(|d| (d.id.clone(), d.clone())).collect(), s.seen.clone())
        };
        let mut drives = Vec::new();
        let mut appeared = Vec::new();
        for f in &found {
            let same = previously.get(&f.dev) == Some(&f.bytes);
            let drive = match known.get(&f.dev) {
                Some(d) if same => d.clone(),
                _ => {
                    let (id, dev) = (f.dev.clone(), device.clone());
                    match self
                        .with_drive(move |s| s.inspect(&id, &dev).map_err(|e| error(code::FAILED, e)))
                        .await
                    {
                        Ok(d) => d,
                        Err(e) => {
                            log::warn!("backupd: can't read drive {}: {}", f.dev, e.message);
                            continue;
                        }
                    }
                }
            };
            if !same && drive.set_up {
                log::info!("backupd: backup drive {} plugged in", drive.id);
                appeared.push(drive.id.clone());
            }
            drives.push(drive);
        }
        drives.sort_by(|a, b| a.id.cmp(&b.id));
        let seen = found.into_iter().map(|f| (f.dev, f.bytes)).collect();
        let changed = drives != self.status().drives;
        if changed {
            self.update(|s| {
                s.status.drives = drives;
                s.seen = seen;
            });
        } else {
            self.state.lock().expect("state lock").seen = seen;
        }
        self.note_drives().await;
        appeared
    }

    /// Mount drive `id` and see what's on it.
    fn inspect(&self, id: &str, device: &str) -> Result<Drive, String> {
        let bytes =
            drives::list(&self.config.drives).into_iter().find(|d| d.dev == id).map_or(0, |d| d.bytes);
        let mount = drives::mount(&self.config.drives, id)?;
        let free = drives::space(&mount.path).map_or(0, |(_, free)| free);
        let set = BackupSet::open(&mount.path);
        let last = match &set {
            Some(set) => set.list(device).map_err(|e| e.to_string())?.into_iter().find(|b| b.this_device),
            None => None,
        };
        Ok(Drive { id: id.into(), bytes, free, set_up: set.is_some(), last })
    }

    /// Refresh one drive's entry after writing to it.
    async fn reinspect(self: &Arc<Self>, id: &str) {
        let device = self.device().await.unwrap_or_default();
        let id_owned = id.to_owned();
        let inspected =
            self.with_drive(move |s| s.inspect(&id_owned, &device).map_err(|e| error(code::FAILED, e)));
        if let Ok(drive) = inspected.await {
            self.update(|s| {
                if let Some(d) = s.status.drives.iter_mut().find(|d| d.id == drive.id) {
                    *d = drive;
                }
            });
            self.note_drives().await;
        }
    }

    /// Mark the service busy with `doing` on `drive`, or refuse if it already is.
    fn start(&self, drive: &str, doing: Doing) -> Result<(), BusError> {
        let mut s = self.state.lock().expect("state lock");
        if let Some(b) = &s.status.busy {
            let what = match b.doing {
                Doing::BackingUp => "backing up",
                Doing::Restoring => "restoring",
            };
            return Err(error(code::BUSY, format!("already {what} on {}", b.drive)));
        }
        if !s.status.drives.iter().any(|d| d.id == drive) {
            return Err(error(code::NOT_FOUND, format!("no drive {drive} is plugged in")));
        }
        s.status.busy = Some(Busy { drive: drive.into(), doing, done: 0, total: 0 });
        drop(s);
        self.changed.notify_one();
        Ok(())
    }

    /// Clear the busy mark, recording how it went.
    fn finish<T>(&self, result: &Result<T, BusError>) {
        self.update(|s| {
            s.status.busy = None;
            s.status.error = result.as_ref().err().map(|e| e.message.clone());
        });
    }

    /// A progress callback that updates the status, at most a few times a second.
    fn progress(self: &Arc<Self>) -> impl FnMut(u64, u64) + Send + 'static {
        let this = self.clone();
        let mut last = std::time::Instant::now();
        move |done, total| {
            if done < total && last.elapsed() < Duration::from_millis(250) {
                return;
            }
            last = std::time::Instant::now();
            this.update(|s| {
                if let Some(b) = &mut s.status.busy {
                    b.done = done;
                    b.total = total;
                }
            });
        }
    }

    async fn setup(self: &Arc<Self>, drive: &str) -> Result<(), BusError> {
        let id = drive.to_owned();
        self.with_drive(move |this| {
            let mount = drives::mount(&this.config.drives, &id).map_err(|e| error(code::NOT_FOUND, e))?;
            BackupSet::create(&mount.path)?;
            Ok(())
        })
        .await?;
        log::info!("backupd: drive {drive} is now a backup drive");
        self.reinspect(drive).await;
        Ok(())
    }

    async fn back_up(self: &Arc<Self>, drive: &str) -> Result<BackedUp, BusError> {
        self.start(drive, Doing::BackingUp)?;
        let result = self.back_up_now(drive).await;
        self.finish(&result);
        self.update(|s| match &result {
            Ok(_) => drop(s.drive_failed.remove(drive)),
            Err(_) => drop(s.drive_failed.insert(drive.to_owned(), std::time::Instant::now())),
        });
        self.reinspect(drive).await;
        match &result {
            Ok(b) => log::info!(
                "backupd: backed up to {drive}: {} ({} blobs, {} bytes copied)",
                b.backup.name,
                b.blobs_copied,
                b.bytes_copied
            ),
            Err(e) => log::error!("backupd: backing up to {drive} failed: {}", e.message),
        }
        result
    }

    async fn back_up_now(self: &Arc<Self>, drive: &str) -> Result<BackedUp, BusError> {
        let id = drive.to_owned();
        let mut progress = self.progress();
        self.with_drive(move |this| {
            let mount = drives::mount(&this.config.drives, &id).map_err(|e| error(code::NOT_FOUND, e))?;
            let set = BackupSet::open(&mount.path)
                .ok_or_else(|| error(code::NOT_SET_UP, format!("drive {id} isn't a backup drive yet")))?;
            let (db, blobs) = (this.config.db_file()?, this.config.db_dir.join("blobs"));
            let (left_out, now) = (offsite::left_out(true), now_ms());
            let again = ON_PLUG_IN.as_millis() as i64;
            let passwords = this.passwords();
            let source = offsite::run::Source { db: &db, blobs: &blobs, passwords: passwords.as_deref() };
            let written = set.back_up(&source, &left_out, now, again, &mut progress)?;
            let pruned = set.prune(&written.backup.device, &left_out, now)?;
            Ok(BackedUp {
                backup: written.backup,
                blobs_copied: written.blobs_copied,
                bytes_copied: written.bytes_copied,
                pruned,
            })
        })
        .await
    }

    /// The password vault, sealed, to back up. One that can't be read mustn't keep
    /// everything else from being backed up.
    fn passwords(&self) -> Option<Vec<u8>> {
        passwordsd::backup::read(&self.config.passwords_dir.join("vault.db")).unwrap_or_else(|e| {
            log::error!("backupd: saved passwords aren't in this backup: {e}");
            None
        })
    }

    /// Give passwordsd the vault `sealed` from a backup.
    async fn restore_passwords(&self, sealed: &[u8]) -> PasswordsBack {
        let file = format!("restore-{}.json", uuid::Uuid::now_v7());
        let at = self.config.passwords_dir.join(&file);
        let restored = match std::fs::write(&at, sealed) {
            Ok(()) => self
                .bus
                .request(passwords::SERVICE, passwords::method::RESTORE, json!({"file": file}))
                .await
                .map_err(|e| e.to_string())
                .and_then(|v| serde_json::from_value::<RestoredVault>(v).map_err(|e| e.to_string())),
            Err(e) => Err(e.to_string()),
        };
        let _ = std::fs::remove_file(&at);
        match restored {
            Ok(r) => PasswordsBack {
                brought_back: r.brought_back,
                problem: r.other_vault.then(|| {
                    "This device has saved passwords of its own, so the backup's were left out.".into()
                }),
            },
            Err(e) => {
                log::error!("backupd: restoring saved passwords failed: {e}");
                PasswordsBack {
                    brought_back: 0,
                    problem: Some(format!("The saved passwords couldn't be restored: {e}")),
                }
            }
        }
    }

    async fn backups(self: &Arc<Self>, drive: &str) -> Result<BackupsResult, BusError> {
        let device = self.device().await?;
        let id = drive.to_owned();
        self.with_drive(move |this| {
            let mount = drives::mount(&this.config.drives, &id).map_err(|e| error(code::NOT_FOUND, e))?;
            let set = BackupSet::open(&mount.path)
                .ok_or_else(|| error(code::NOT_SET_UP, format!("drive {id} isn't a backup drive")))?;
            Ok(BackupsResult { backups: set.list(&device)? })
        })
        .await
    }

    async fn restore(self: &Arc<Self>, p: RestoreBackupParams) -> Result<WentBack, BusError> {
        self.start(&p.drive, Doing::Restoring)?;
        let result = self.restore_now(&p).await;
        self.finish(&result);
        match &result {
            Ok(w) => log::warn!(
                "backupd: restored {} from {}: {} documents put back, {} brought back, {} deleted",
                p.name,
                p.drive,
                w.changed,
                w.brought_back,
                w.deleted
            ),
            Err(e) => log::error!("backupd: restoring {} failed: {}", p.name, e.message),
        }
        result
    }

    /// Go back to a restore point, for an app: dbd takes `go_back` only from system
    /// services.
    async fn go_back(self: &Arc<Self>, p: GoBackToParams) -> Result<WentBack, BusError> {
        self.go_back_with(json!({"taken": p.taken})).await
    }

    /// dbd's `go_back` with `params`, remembered so it can be undone.
    async fn go_back_with(self: &Arc<Self>, params: Value) -> Result<WentBack, BusError> {
        let taken = params["taken"].as_i64().unwrap_or_default();
        let done: db::GoBackResult = call(&self.bus, db::method::GO_BACK, params, Some(DB_TIMEOUT)).await?;
        let went = WentBack {
            taken,
            changed: done.changed,
            brought_back: done.brought_back,
            deleted: done.deleted,
            passwords: None,
        };
        // Having changed nothing, it leaves an earlier one to undo.
        if done.change_set.is_some() {
            self.update(|s| {
                s.went_back_set = done.change_set;
                s.status.went_back = Some(went.clone());
            });
        }
        Ok(went)
    }

    async fn undo_go_back(self: &Arc<Self>) -> Result<(), BusError> {
        let set = self.state.lock().expect("state lock").went_back_set;
        let set = set.ok_or_else(|| error(code::NOT_FOUND, "there's nothing to undo"))?;
        let _: Value =
            call(&self.bus, db::method::UNDO, json!({"change_set": set}), Some(DB_TIMEOUT)).await?;
        self.update(|s| {
            // Not a newer one's, gone back to meanwhile.
            if s.went_back_set == Some(set) {
                (s.went_back_set, s.status.went_back) = (None, None);
            }
        });
        Ok(())
    }

    async fn restore_now(self: &Arc<Self>, p: &RestoreBackupParams) -> Result<WentBack, BusError> {
        let device = self.device().await?;
        let (id, name) = (p.drive.clone(), p.name.clone());
        let mut progress = self.progress();
        // Where dbd's `go_back` looks for it.
        let file = format!("restore-{}.docs", uuid::Uuid::now_v7());
        let at = self.config.db_dir.join("points").join(&file);
        let to = at.clone();
        // Blobs too, so the documents find every one they refer to.
        let fetched = self
            .with_drive(move |this| {
                let mount = drives::mount(&this.config.drives, &id).map_err(|e| error(code::NOT_FOUND, e))?;
                let set = BackupSet::open(&mount.path)
                    .ok_or_else(|| error(code::NOT_SET_UP, format!("drive {id} isn't a backup drive")))?;
                let left_out = offsite::left_out(true);
                let passwords = set.passwords(&name)?;
                Ok((
                    set.fetch(&name, &left_out, &this.config.db_dir.join("blobs"), &to, &mut progress)?,
                    passwords,
                ))
            })
            .await;
        let result = match fetched {
            Ok((taken, passwords)) => {
                let other = !p.name.starts_with(&format!("{device}/"));
                let mut went =
                    self.go_back_with(json!({"taken": taken, "file": file, "replace": other})).await;
                if let (Ok(w), Some(sealed)) = (&mut went, passwords) {
                    w.passwords = Some(self.restore_passwords(&sealed).await);
                }
                went
            }
            Err(e) => Err(e),
        };
        let _ = std::fs::remove_file(&at);
        result
    }

    /// Back up to every backup drive that's due.
    async fn automatic(self: &Arc<Self>, appeared: &[String]) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64);
        let failed = self.state.lock().expect("state lock").drive_failed.clone();
        let waits = |id: &String| {
            !appeared.contains(id) && failed.get(id).is_some_and(|t| t.elapsed() < offsite::RETRY)
        };
        let due: Vec<String> = self
            .status()
            .drives
            .iter()
            .filter(|d| d.set_up && !waits(&d.id))
            .filter(|d| {
                let age = d.last.as_ref().map_or(i64::MAX, |b| now - b.taken);
                let limit = if appeared.contains(&d.id) { ON_PLUG_IN } else { EVERY };
                age > limit.as_millis() as i64
            })
            .map(|d| d.id.clone())
            .collect();
        for id in due {
            if self.status().busy.is_none() {
                let _ = self.back_up(&id).await;
            }
        }
    }

    /// Run `f` on a blocking thread.
    async fn blocking<T: Send + 'static>(
        f: impl FnOnce() -> Result<T, BusError> + Send + 'static,
    ) -> Result<T, BusError> {
        tokio::task::spawn_blocking(f).await.map_err(|e| error(code::FAILED, e.to_string()))?
    }

    fn offsite_record(&self) -> PathBuf {
        self.config.state_dir.join("offsite.db")
    }

    /// The offsite keys kept in secretsd, if offsite backup is set up.
    async fn offsite_keys(&self) -> Result<Option<offsite::Keys>, BusError> {
        let params = json!({"name": offsite::SECRET});
        match self.bus.request(secrets::SERVICE, secrets::method::GET, params).await {
            Ok(v) => {
                let keys = v["value"]
                    .as_str()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .and_then(|v| offsite::Keys::from_secret(&v));
                keys.map(Some)
                    .ok_or_else(|| error(code::FAILED, "the offsite keys kept in secrets are damaged"))
            }
            Err(bus_client::CallError::Bus(e)) if e.code == "not_found" => Ok(None),
            Err(e) => Err(error(code::FAILED, format!("secrets: {e}"))),
        }
    }

    /// `computers_key`, for computersd alone.
    async fn computers_key(&self, from: Option<Sender>) -> Result<Value, BusError> {
        if from != Some(Sender::Service(protocol::computers::SERVICE.into())) {
            return Err(error(bus_code::PERMISSION_DENIED, "only the computers service may have that key"));
        }
        let keys = self.offsite_keys().await?;
        let keys = keys.ok_or_else(|| error(code::NOT_SET_UP, "offsite backup isn't set up"))?;
        Ok(to_value(ComputersKey { key: hex::encode(*keys.vault.computers_key()) }))
    }

    /// Fill in the status at startup. session starts every service at once, so secretsd
    /// (which keeps the offsite keys) or dbd may not be up yet: then again once they are,
    /// or offsite backup and sync would stay off until the next restart. Requests are
    /// served meanwhile.
    async fn load(self: &Arc<Self>) {
        let mut late = Vec::new();
        for name in [secrets::SERVICE, db::SERVICE] {
            if !is_up(&self.bus, name).await.unwrap_or(false) {
                late.push(name);
            }
        }
        self.load_offsite().await;
        self.load_sync().await;
        if late.is_empty() {
            return;
        }
        let service = self.clone();
        tokio::spawn(async move {
            for name in late {
                if let Err(e) = wait_for_service(&service.bus, "backupd", name).await {
                    return log::error!("backupd: {e}");
                }
            }
            service.load_offsite().await;
            service.load_sync().await;
            service.changed.notify_one();
        });
    }

    /// Fill in the offsite status from the record and secretsd.
    async fn load_offsite(&self) {
        let path = self.offsite_record();
        let loaded = Self::blocking(move || {
            let state = offsite::state::State::open(&path)?;
            Ok((
                state.setting::<bool>("leave_out_mail")?.unwrap_or(true),
                state.setting::<u64>("limit")?.unwrap_or(offsite::DEFAULT_LIMIT),
                state.last_run::<OffsiteBackedUp>()?,
                state.setting::<OffsiteTested>("last_test")?,
                state.setting::<Kept>("drive_kept")?,
                state.setting::<Kept>("server_kept")?,
                state.setting::<String>(RESET_KEY)?,
            ))
        })
        .await;
        // passwordsd may have missed it, or have a new vault.
        if let Ok((.., Some(key))) = &loaded {
            self.give_reset_key(key).await;
        }
        let keys = self.offsite_keys().await;
        self.update(|s| {
            let o = &mut s.status.offsite;
            // From a load before secretsd was up.
            o.error = None;
            match loaded {
                Ok((leave_out_mail, limit, last, last_test, drive, server, reset_key)) => {
                    o.resets_passwords = reset_key.is_some();
                    (s.drive, s.server) = (drive, server);
                    // Set up before this was remembered.
                    if s.server.is_none() && matches!(&keys, Ok(Some(_))) {
                        s.server = Some(Kept {
                            since: now_ms(),
                            good: last.as_ref().map(|l| l.taken),
                            restored: last_test.as_ref().filter(|t| t.problem_count == 0).map(|t| t.tested),
                        });
                    }
                    (o.leave_out_mail, o.limit, o.last) = (leave_out_mail, limit, last);
                    o.last_test = last_test;
                }
                Err(e) => o.error = Some(e.message),
            }
            match &keys {
                Ok(k) => {
                    o.set_up = k.is_some();
                    o.server = k.as_ref().map(|k| k.server.clone());
                }
                Err(e) => o.error = Some(e.message.clone()),
            }
        });
    }

    async fn offsite_setup(self: &Arc<Self>, p: OffsiteSetupParams) -> Result<OffsiteSetUp, BusError> {
        let _held = self
            .offsite_lock
            .try_lock()
            .map_err(|_| error(code::BUSY, "an offsite backup is in progress"))?;
        if self.offsite_keys().await?.is_some() {
            return Err(error(code::SET_UP, "offsite backup is set up already"));
        }
        let name = p.name.clone().unwrap_or_else(hostname);
        let (kdf, allow_http) = (self.config.kdf, self.config.allow_http);
        let (keys, recovery) = Self::blocking(move || match &p.recovery_code {
            // Joining a vault: the code is the one the person already has.
            Some(code) => {
                let keys = offsite::join(&p.server, &p.invite, code, &name, allow_http)?;
                let code = backup_crypto::RecoveryCode::parse(code).expect("join parsed it");
                Ok((keys, code))
            }
            None => Ok(offsite::set_up(&p.server, &p.invite, &name, kdf, allow_http)?),
        })
        .await?;
        let value = serde_json::to_string(&keys.to_secret()).expect("keys serialize");
        self.bus
            .request(secrets::SERVICE, secrets::method::PUT, json!({"name": offsite::SECRET, "value": value}))
            .await
            .map_err(|e| error(code::FAILED, format!("keeping the keys in secrets: {e}")))?;
        // A new vault: nothing of it is uploaded yet.
        let path = self.offsite_record();
        Self::blocking(move || Ok(offsite::state::State::open(&path)?.forget_uploads()?)).await?;
        log::info!("backupd: offsite backup set up with {}", keys.server);
        self.update(|s| {
            let o = &mut s.status.offsite;
            (o.set_up, o.server, o.last, o.error) = (true, Some(keys.server.clone()), None, None);
            o.last_test = None;
        });
        self.keep_reset_key(&recovery).await?;
        let fresh = Kept { since: now_ms(), ..Kept::default() };
        self.remember("server_kept", |s| &mut s.server, |k| *k = Some(fresh)).await;
        Ok(OffsiteSetUp { recovery_code: recovery.display(), advice: backup_crypto::STORAGE_ADVICE.into() })
    }

    /// Remember the public half of `code`'s reset key, and tell passwordsd, so the code
    /// can reset the password vault's passphrase.
    async fn keep_reset_key(&self, code: &backup_crypto::RecoveryCode) -> Result<(), BusError> {
        let key = code.reset_key().to_hex();
        let (path, kept) = (self.offsite_record(), key.clone());
        Self::blocking(move || Ok(offsite::state::State::open(&path)?.set_setting(RESET_KEY, &kept)?))
            .await?;
        self.give_reset_key(&key).await;
        self.update(|s| s.status.offsite.resets_passwords = true);
        Ok(())
    }

    /// Tell passwordsd; if it isn't there, the next start does.
    async fn give_reset_key(&self, key: &str) {
        let params = json!({"key": key});
        if let Err(e) = self.bus.request(passwords::SERVICE, passwords::method::SET_RESET_KEY, params).await {
            log::warn!("backupd: telling passwordsd which recovery code resets its passphrase: {e}");
        }
    }

    /// Check that the person has the right recovery code, and let it reset the password
    /// vault's passphrase.
    async fn offsite_check_code(&self, p: OffsiteCheckCodeParams) -> Result<(), BusError> {
        let keys = self
            .offsite_keys()
            .await?
            .ok_or_else(|| error(code::NOT_SET_UP, "offsite backup isn't set up"))?;
        let code = Self::blocking(move || Ok(offsite::check_code(&keys, &p.recovery_code)?)).await?;
        self.keep_reset_key(&code).await
    }

    async fn offsite_back_up(self: &Arc<Self>) -> Result<OffsiteBackedUp, BusError> {
        // A test can take hours: it stops after the file it's on, and carries on later.
        let test = self.test_stop.lock().expect("test lock").take();
        let _held = if let Some(stop) = test {
            stop.store(true, Ordering::Relaxed);
            self.offsite_lock.lock().await
        } else {
            self.offsite_lock
                .try_lock()
                .map_err(|_| error(code::BUSY, "an offsite backup is already in progress"))?
        };
        let keys = self
            .offsite_keys()
            .await?
            .ok_or_else(|| error(code::NOT_SET_UP, "offsite backup isn't set up"))?;
        self.update(|s| s.status.offsite.busy = Some(Progress::bytes(0, None)));
        let result = self.offsite_now(keys).await;
        self.update(|s| {
            let o = &mut s.status.offsite;
            o.busy = None;
            match &result {
                Ok(r) => (o.last, o.error) = (Some(r.clone()), None),
                Err(e) => o.error = Some(e.message.clone()),
            }
        });
        if let Ok(r) = &result {
            let set = |k: &mut Option<Kept>| {
                k.get_or_insert(Kept { since: r.taken, ..Kept::default() }).good = Some(r.taken);
            };
            self.remember("server_kept", |s| &mut s.server, set).await;
        }
        match &result {
            Ok(r) => log::info!(
                "backupd: backed up offsite: {} ({} documents, {} blobs; {} pieces in {} objects, {} bytes sent)",
                r.name,
                r.docs,
                r.blobs,
                r.pieces_uploaded,
                r.objects_uploaded,
                r.bytes_uploaded
            ),
            Err(e) => log::error!("backupd: backing up offsite failed: {}", e.message),
        }
        result
    }

    async fn offsite_now(self: &Arc<Self>, keys: offsite::Keys) -> Result<OffsiteBackedUp, BusError> {
        let OffsiteStatus { leave_out_mail, limit, .. } = self.status().offsite;
        let left_out = offsite::left_out(leave_out_mail);
        let (db, blobs) = (self.config.db_file()?, self.config.db_dir.join("blobs"));
        let (path, spool) = (self.offsite_record(), self.config.state_dir.join("offsite.spool"));
        let mut progress = self.offsite_progress(|o| &mut o.busy);
        let this = self.clone();
        Self::blocking(move || {
            let passwords = this.passwords();
            let mut state = offsite::state::State::open(&path)?;
            let client = keys.client(limit);
            let now = now_ms();
            let verified: i64 = state.setting("verified")?.unwrap_or(0);
            if now - verified > offsite::VERIFY_EVERY.as_millis() as i64 {
                let gone = offsite::run::verify(&client, &mut state)?;
                if gone > 0 {
                    log::warn!(
                        "backupd: {gone} uploaded pieces aren't on the server any more; sending them again"
                    );
                }
                state.set_setting("verified", &now)?;
            }
            let source = offsite::run::Source { db: &db, blobs: &blobs, passwords: passwords.as_deref() };
            let target = offsite::run::Target { vault: &keys.vault, client: &client, left_out: &left_out };
            let report = offsite::run::back_up(&source, &target, &mut state, &spool, now, &mut progress)?;
            state.add_run(now, &report)?;
            Ok(report)
        })
        .await
    }

    /// Restore the newest offsite backup into a scratch directory and compare it with
    /// the live data (see [`offsite::restore::test`]). No backup runs meanwhile.
    async fn offsite_test(self: &Arc<Self>, p: OffsiteTestParams) -> Result<OffsiteTested, BusError> {
        let _held = self
            .offsite_lock
            .try_lock()
            .map_err(|_| error(code::BUSY, "an offsite backup is in progress"))?;
        let stop = Arc::new(AtomicBool::new(false));
        *self.test_stop.lock().expect("test lock") = (!p.keep).then(|| stop.clone());
        let keys = self
            .offsite_keys()
            .await?
            .ok_or_else(|| error(code::NOT_SET_UP, "offsite backup isn't set up"))?;
        let device = self.device().await?;
        self.update(|s| s.status.offsite.testing = Some(Progress::bytes(0, None)));
        let (db, blobs) = (self.config.db_file()?, self.config.db_dir.join("blobs"));
        let (record, dir) = (self.offsite_record(), self.config.state_dir.join("restore-test"));
        let mut progress = self.offsite_progress(|o| &mut o.testing);
        let result = Self::blocking(move || {
            let live = offsite::run::Source { db: &db, blobs: &blobs, passwords: None };
            let client = keys.client(0);
            let vault = &keys.vault;
            let mut state = offsite::state::State::open(&record)?;
            let now = now_ms();
            let files = if p.keep {
                Files::Keep
            } else {
                Files::Check(Check { state: &mut state, now, since: now - health::TEST_EVERY, stop: &stop })
            };
            let scratch = offsite::restore::Scratch { dir: &dir, files };
            let (report, damaged) =
                offsite::restore::test(vault, &client, &device, &live, scratch, now, &mut progress)?;
            if let Some(object) = damaged {
                state.add_damaged(&object)?;
            }
            state.set_setting("last_test", &report)?;
            if report.problem_count > 0 {
                // The next backup checks what's on the server, to send again what isn't.
                state.set_setting("verified", &0)?;
            }
            Ok(report)
        })
        .await;
        *self.test_stop.lock().expect("test lock") = None;
        self.update(|s| {
            let o = &mut s.status.offsite;
            o.testing = None;
            if let Ok(r) = &result {
                o.last_test = Some(r.clone());
            }
        });
        if let Ok(r) = &result
            && r.problem_count == 0
        {
            let set = |k: &mut Option<Kept>| {
                k.get_or_insert(Kept { since: r.tested, ..Kept::default() }).restored = Some(r.tested);
            };
            self.remember("server_kept", |s| &mut s.server, set).await;
        }
        match &result {
            Ok(r) if r.problem_count == 0 => log::info!(
                "backupd: tested offsite backup {}: {} documents and {} blobs came back ({} the same, {} changed since)",
                r.name,
                r.docs,
                r.blobs,
                r.same,
                r.changed_since
            ),
            Ok(r) => log::error!(
                "backupd: offsite backup {} has {} problems: {}",
                r.name,
                r.problem_count,
                r.problems.join("; ")
            ),
            Err(e) => log::error!("backupd: testing the offsite backup failed: {}", e.message),
        }
        result
    }

    /// A progress callback for the offsite status's field `of`, at most a few times a
    /// second.
    fn offsite_progress(
        self: &Arc<Self>,
        of: fn(&mut OffsiteStatus) -> &mut Option<Progress>,
    ) -> impl FnMut(u64, u64) + Send + 'static {
        let this = self.clone();
        let mut last = std::time::Instant::now();
        move |done: u64, total: u64| {
            if done < total && last.elapsed() < Duration::from_millis(250) {
                return;
            }
            last = std::time::Instant::now();
            this.update(|s| {
                *of(&mut s.status.offsite) = Some(Progress::bytes(done, (total > 0).then_some(total)))
            });
        }
    }

    async fn offsite_settings(self: &Arc<Self>, p: OffsiteSettingsParams) -> Result<OffsiteStatus, BusError> {
        let path = self.offsite_record();
        let change = p.clone();
        Self::blocking(move || {
            let state = offsite::state::State::open(&path)?;
            if let Some(v) = change.leave_out_mail {
                state.set_setting("leave_out_mail", &v)?;
            }
            if let Some(v) = change.limit {
                state.set_setting("limit", &v)?;
            }
            Ok(())
        })
        .await?;
        self.update(|s| {
            let o = &mut s.status.offsite;
            o.leave_out_mail = p.leave_out_mail.unwrap_or(o.leave_out_mail);
            o.limit = p.limit.unwrap_or(o.limit);
        });
        Ok(self.status().offsite)
    }

    /// Fill in the sync status: the switch kept here, the types dbd keeps.
    async fn load_sync(&self) {
        let path = self.offsite_record();
        let on = Self::blocking(move || {
            Ok(offsite::state::State::open(&path)?.setting::<bool>("sync_on")?.unwrap_or(false))
        })
        .await;
        let types = call::<db::SyncTypes>(&self.bus, db::method::SYNC_TYPES, Value::Null, None).await;
        self.update(|s| {
            let y = &mut s.status.sync;
            match on {
                Ok(on) => y.on = on,
                Err(e) => y.error = Some(e.message),
            }
            if let Ok(t) = types {
                y.types = t.types;
            }
        });
    }

    async fn sync_settings(self: &Arc<Self>, p: SyncSettingsParams) -> Result<SyncStatus, BusError> {
        if p.on == Some(true) && !self.status().offsite.set_up {
            return Err(error(
                code::NOT_SET_UP,
                "sync goes through the offsite backup server: set that up first",
            ));
        }
        if let Some(types) = &p.types {
            call::<Value>(&self.bus, db::method::SET_SYNC_TYPES, json!({"types": types}), None).await?;
        }
        if let Some(on) = p.on {
            let path = self.offsite_record();
            Self::blocking(move || Ok(offsite::state::State::open(&path)?.set_setting("sync_on", &on)?))
                .await?;
        }
        self.update(|s| {
            let y = &mut s.status.sync;
            y.on = p.on.unwrap_or(y.on);
            if let Some(types) = p.types {
                y.types = types;
            }
        });
        if self.status().sync.on {
            self.sync_soon();
        }
        Ok(self.status().sync)
    }

    /// One sync round: send what changed here, take in what the vault's other
    /// devices sent.
    async fn sync_now(self: &Arc<Self>) -> Result<SyncRun, BusError> {
        let _held = self.sync_lock.try_lock().map_err(|_| error(code::BUSY, "sync is running already"))?;
        let keys = self
            .offsite_keys()
            .await?
            .ok_or_else(|| error(code::NOT_SET_UP, "offsite backup isn't set up"))?;
        let types = call::<db::SyncTypes>(&self.bus, db::method::SYNC_TYPES, Value::Null, None).await?.types;
        self.update(|s| s.status.sync.types = types.clone());
        self.update(|s| s.status.sync.busy = true);
        let (path, bus, runtime) =
            (self.offsite_record(), self.bus.clone(), tokio::runtime::Handle::current());
        let result = Self::blocking(move || {
            let mut state = offsite::state::State::open(&path)?;
            let of_files = offsite::sync::FILE_TYPES.map(str::to_owned);
            let types: Vec<String> = types.into_iter().chain(of_files).collect();
            let cursor = offsite::sync::cursor_for(
                state.setting("sync_cursor")?.unwrap_or(0),
                &state.setting::<Vec<String>>("sync_cursor_types")?.unwrap_or_default(),
                &types,
            );
            let sync_keys = backup_crypto::sync::SyncKeys::new(&keys.vault);
            let mut replica = offsite::sync::DbReplica::new(bus, runtime);
            let done = offsite::sync::sync_once(&keys.client(0), &sync_keys, &mut replica, cursor)?;
            state.take_in(&done.told)?;
            // The types first: cut short between the two, the old cursor only means
            // taking some in again.
            if cursor == 0 {
                state.set_setting("sync_cursor", &0u64)?;
            }
            state.set_setting("sync_cursor_types", &types)?;
            state.set_setting("sync_cursor", &done.cursor)?;
            Ok(SyncRun {
                at: now_ms(),
                sent: done.sent as u32,
                received: done.received as u32,
                changed: done.changed as u32,
                skipped: done.skipped as u32,
            })
        })
        .await;
        match &result {
            Ok(r) if r.sent > 0 || r.changed > 0 || r.skipped > 0 => log::info!(
                "backupd: synced: {} sent, {} received ({} changed something), {} skipped",
                r.sent,
                r.received,
                r.changed,
                r.skipped
            ),
            Ok(_) => {}
            Err(e) => log::warn!("backupd: sync failed: {}", e.message),
        }
        self.update(|s| {
            let y = &mut s.status.sync;
            y.busy = false;
            match &result {
                Ok(r) => (y.last, y.error) = (Some(r.clone()), None),
                Err(e) => y.error = Some(e.message.clone()),
            }
        });
        if result.is_ok() {
            let this = self.clone();
            tokio::spawn(async move {
                this.share_files().await;
                this.take_in_files().await;
            });
        }
        result
    }

    /// Have the server let go of files erased everywhere ([`offsite::removing`]), then
    /// tell the vault where the files of synced documents are, sending any it hasn't
    /// got ([`offsite::files::share`]). Not while a backup runs, which sends them too:
    /// the next round comes in a minute.
    async fn share_files(self: &Arc<Self>) {
        let Ok(_held) = self.offsite_lock.try_lock() else { return };
        let Ok(Some(keys)) = self.offsite_keys().await else { return };
        let limit = self.status().offsite.limit;
        let blobs = self.config.db_dir.join("blobs");
        let db = match self.config.db_file() {
            Ok(db) => db,
            Err(e) => return log::warn!("backupd: can't share files: {}", e.message),
        };
        let path = self.offsite_record();
        let shared = Self::blocking(move || {
            let mut state = offsite::state::State::open(&path)?;
            let source = offsite::run::Source { db: &db, blobs: &blobs, passwords: None };
            let client = keys.client(limit);
            // One that fails mustn't keep the other from being done, nor be tried every
            // minute: it may download a pack each time.
            let failed: i64 = state.setting("removing_failed")?.unwrap_or(0);
            if now_ms() - failed > REMOVING_AGAIN.as_millis() as i64 {
                match offsite::removing::remove(&source, &keys.vault, &client, &mut state) {
                    Ok(0) => {}
                    Ok(n) => log::info!("backupd: asked the server to remove {n} erased files in 30 days"),
                    Err(e) => {
                        log::warn!("backupd: asking the server to remove erased files failed: {e}");
                        state.set_setting("removing_failed", &now_ms())?;
                    }
                }
            }
            Ok(offsite::files::share(&source, &keys.vault, &client, &mut state)?)
        })
        .await;
        match shared {
            Ok(0) => {}
            Ok(n) => log::info!("backupd: told the vault's devices where {n} files are"),
            Err(e) => log::warn!("backupd: sharing files failed: {}", e.message),
        }
    }

    /// Import the files sent from the user's other computers ([`incoming`]), and tell
    /// those computers at once.
    async fn take_in_files(self: &Arc<Self>) {
        let Ok(_held) = self.incoming_lock.try_lock() else { return };
        if !self.status().sync.types.iter().any(|t| t == incoming::TYPE) {
            return;
        }
        let Ok(Some(keys)) = self.offsite_keys().await else { return };
        let dir = self.config.state_dir.join("incoming");
        match incoming::take_in(&self.bus, keys, &self.offsite_record(), &dir).await {
            Ok(0) => {}
            Ok(_) => self.sync_soon(),
            Err(e) => log::warn!("backupd: taking in files sent from another computer failed: {e}"),
        }
    }

    /// Another round of sync, in the background.
    fn sync_soon(self: &Arc<Self>) {
        let this = self.clone();
        tokio::spawn(async move {
            let _ = this.sync_now().await;
        });
    }

    /// Start an automatic offsite backup if one is due.
    fn offsite_if_due(self: &Arc<Self>) {
        let due = {
            let mut s = self.state.lock().expect("state lock");
            let o = &s.status.offsite;
            let age = o.last.as_ref().map_or(i64::MAX, |l| now_ms() - l.taken);
            let due = o.set_up
                && o.busy.is_none()
                && age > offsite::EVERY.as_millis() as i64
                && s.offsite_started.is_none_or(|t| t.elapsed() > offsite::RETRY);
            if due {
                s.offsite_started = Some(std::time::Instant::now());
            }
            due
        };
        if due {
            let this = self.clone();
            tokio::spawn(async move {
                let _ = this.offsite_back_up().await;
            });
        }
    }

    /// Start an automatic test of the newest server backup if one is due, once the
    /// device has settled.
    fn test_if_due(self: &Arc<Self>) {
        if self.started.elapsed() < health::GRACE {
            return;
        }
        let due = {
            let mut s = self.state.lock().expect("state lock");
            let due = health::test_due(s.server.as_ref(), &s.status.offsite, now_ms())
                && s.test_started.is_none_or(|t| t.elapsed() > TEST_RETRY);
            if due {
                s.test_started = Some(std::time::Instant::now());
            }
            due
        };
        if due {
            let this = self.clone();
            tokio::spawn(async move {
                let tested = this.offsite_test(OffsiteTestParams::default()).await;
                if tested.is_err_and(|e| e.code == code::BUSY) {
                    // A backup started first: the test goes after it.
                    this.state.lock().expect("state lock").test_started = None;
                }
            });
        }
    }

    async fn call(self: &Arc<Self>, method: &str, params: Value) -> Result<Value, BusError> {
        let drive = || parse::<DriveParams>(params.clone()).map(|p| p.drive);
        match method {
            method::STATUS => Ok(to_value(self.status())),
            method::SETUP => self.setup(&drive()?).await.map(|()| Value::Null),
            method::BACK_UP => self.back_up(&drive()?).await.map(to_value),
            method::BACKUPS => self.backups(&drive()?).await.map(to_value),
            method::RESTORE => self.restore(parse(params)?).await.map(to_value),
            method::GO_BACK => self.go_back(parse(params)?).await.map(to_value),
            method::UNDO_GO_BACK => self.undo_go_back().await.map(|()| Value::Null),
            method::FORGET_DRIVES => {
                self.remember("drive_kept", |s| &mut s.drive, |k| *k = None).await;
                Ok(Value::Null)
            }
            method::OFFSITE_CHECK_CODE => self.offsite_check_code(parse(params)?).await.map(|()| Value::Null),
            method::OFFSITE_SETUP => self.offsite_setup(parse(params)?).await.map(to_value),
            method::OFFSITE_BACK_UP => self.offsite_back_up().await.map(to_value),
            method::OFFSITE_TEST => self.offsite_test(parse(params)?).await.map(to_value),
            method::OFFSITE_SETTINGS => self.offsite_settings(parse(params)?).await.map(to_value),
            method::SYNC_SETTINGS => self.sync_settings(parse(params)?).await.map(to_value),
            method::SYNC_NOW => self.sync_now().await.map(to_value),
            other => Err(error(bus_code::BAD_REQUEST, format!("backup has no method {other:?}"))),
        }
    }
}

/// Call dbd.
async fn call<T: DeserializeOwned>(
    bus: &Client,
    method: &str,
    params: Value,
    timeout: Option<Duration>,
) -> Result<T, BusError> {
    let answer = match timeout {
        Some(t) => bus.request_timeout(db::SERVICE, method, params, t).await,
        None => bus.request(db::SERVICE, method, params).await,
    };
    let value = answer.map_err(|e| match e {
        bus_client::CallError::Bus(e) => error(code::FAILED, format!("db: {}", e.message)),
        bus_client::CallError::Disconnected => error(code::FAILED, "the bus closed the connection"),
    })?;
    serde_json::from_value(value).map_err(|e| error(code::FAILED, format!("db answered oddly: {e}")))
}

/// Serve `config` on `bus`, which must already have claimed `backup`.
pub async fn serve(bus: Client, config: Config) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    config.drives.release_stale();
    let service = Arc::new(Service {
        bus: bus.clone(),
        config,
        state: Mutex::new(State::default()),
        started: std::time::Instant::now(),
        changed: Notify::new(),
        drive_lock: tokio::sync::Mutex::new(()),
        offsite_lock: tokio::sync::Mutex::new(()),
        test_stop: Mutex::default(),
        sync_lock: tokio::sync::Mutex::new(()),
        incoming_lock: tokio::sync::Mutex::new(()),
    });
    service.load().await;
    let watchers: Arc<tokio::sync::Mutex<Vec<u64>>> = Arc::default();

    // Look for drives, and back up to the ones that are due.
    let looking = {
        let service = service.clone();
        tokio::spawn(async move {
            loop {
                let appeared = service.look().await;
                if service.config.automatic {
                    service.offsite_if_due();
                    service.test_if_due();
                    service.automatic(&appeared).await;
                }
                // A backup may have become overdue.
                service.changed.notify_one();
                tokio::time::sleep(POLL).await;
            }
        })
    };
    // Sync while it's on.
    let syncing = {
        let service = service.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(SYNC_EVERY).await;
                let s = service.status();
                if s.sync.on && s.offsite.set_up {
                    let _ = service.sync_now().await;
                }
            }
        })
    };
    // Send watchers the status whenever it changes.
    let pushing = {
        let (service, watchers) = (service.clone(), watchers.clone());
        tokio::spawn(async move {
            // The Activity Monitor hears of drive and offsite backups.
            let seen = tokio::sync::watch::Sender::new(service.status());
            let _drive = activity::follow(
                service.bus.clone(),
                SERVICE,
                "drive",
                seen.subscribe(),
                |s: &BackupStatus| {
                    s.busy.as_ref().map(|b| {
                        let title = match b.doing {
                            Doing::BackingUp => format!("Backing up to drive {}", b.drive),
                            Doing::Restoring => format!("Restoring from drive {}", b.drive),
                        };
                        let total = (b.total > 0).then_some(b.total);
                        activity::Work::new(title, Some(Progress::bytes(b.done, total)))
                    })
                },
            );
            let _offsite = activity::follow(
                service.bus.clone(),
                SERVICE,
                "offsite",
                seen.subscribe(),
                |s: &BackupStatus| {
                    s.offsite
                        .busy
                        .as_ref()
                        .map(|p| activity::Work::new("Backing up offsite", Some(p.clone())))
                },
            );
            let _testing = activity::follow(
                service.bus.clone(),
                SERVICE,
                "offsite-test",
                seen.subscribe(),
                |s: &BackupStatus| {
                    s.offsite
                        .testing
                        .as_ref()
                        .map(|p| activity::Work::new("Testing the offsite backup", Some(p.clone())))
                },
            );
            let mut last = None;
            loop {
                service.changed.notified().await;
                let now = service.status();
                seen.send_if_modified(|s| {
                    let changed = *s != now;
                    *s = now.clone();
                    changed
                });
                if last.as_ref() != Some(&now) {
                    let v = to_value(&now);
                    for &w in watchers.lock().await.iter() {
                        let _ = service.bus.stream(w, v.clone()).await;
                    }
                    last = Some(now);
                }
            }
        })
    };
    while let Some(incoming) = requests.next().await {
        match incoming {
            Incoming::Request { id, method, stream: true, .. } if method == method::WATCH => {
                let _ = bus.stream(id, to_value(service.status())).await;
                watchers.lock().await.push(id);
            }
            Incoming::Request { id, method, .. } if method == method::WATCH => {
                let e = error(bus_code::BAD_REQUEST, "watch must be sent as a streamed request");
                let _ = bus.respond(id, Err(e)).await;
            }
            // Not a method like the others: apps reach those with `service:backup`.
            Incoming::Request { id, method, from, .. } if method == method::COMPUTERS_KEY => {
                let (bus, service) = (bus.clone(), service.clone());
                tokio::spawn(async move {
                    let _ = bus.respond(id, service.computers_key(from).await).await;
                });
            }
            Incoming::Request { id, method, params, .. } => {
                let (bus, service) = (bus.clone(), service.clone());
                tokio::spawn(async move {
                    let answer = service.call(&method, params).await;
                    let _ = bus.respond(id, answer).await;
                });
            }
            Incoming::Cancel { id } => watchers.lock().await.retain(|w| *w != id),
        }
    }
    looking.abort();
    syncing.abort();
    pushing.abort();
    Ok(())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// What the backup server calls this device unless told otherwise.
fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .map(|h| h.trim().to_owned())
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "moxon".into())
}
