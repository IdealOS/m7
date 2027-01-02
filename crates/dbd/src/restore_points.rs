//! Taking local restore points ([`db::Points`]) off the store's thread.
//!
//! dbd takes one an hour when anything but mail changed ([`EVERY`]), reading the
//! database through a connection of its own, and thins old ones out as it goes
//! ([`db::points::to_prune`]). It goes by the newest point's age, so restarting dbd
//! doesn't add any.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use db::export::Reader;
use db::{PointInfo, Points};

use crate::disk::now_ms;

/// How often dbd takes a restore point, when anything changed.
pub const EVERY: Duration = Duration::from_secs(60 * 60);
/// How often it checks whether one is due, first this long after starting, so it
/// isn't part of booting.
pub const CHECK_EVERY: Duration = Duration::from_secs(5 * 60);

/// The types points don't hold.
pub fn left_out() -> Vec<String> {
    [&protocol::mail::TYPES[..], &protocol::chat::TYPES].concat().into_iter().map(String::from).collect()
}

/// The restore points of the database file at `db`.
pub struct RestorePoints {
    points: Mutex<Points>,
    dir: PathBuf,
    db: PathBuf,
    /// When the regular check last looked for changes: if only mail had changed, it
    /// took none, and looking again before [`EVERY`] would read everything for nothing.
    looked: Mutex<Option<Instant>>,
}

impl RestorePoints {
    /// Those kept in `dir`.
    pub fn open(dir: &Path, db: PathBuf) -> db::Result<RestorePoints> {
        Ok(RestorePoints {
            points: Mutex::new(Points::open(dir)?),
            dir: dir.into(),
            db,
            looked: Mutex::new(None),
        })
    }

    pub fn points(&self) -> MutexGuard<'_, Points> {
        self.points.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The backup backupd left here as `file`.
    pub fn backup(&self, file: &str) -> db::Result<(Points, PointInfo)> {
        if file.contains(['/', '\\']) || file.starts_with('.') || file == db::points::FILE {
            return Err(db::Error::Invalid(format!("not a backup's file name: {file:?}")));
        }
        Points::open_file(&self.dir.join(file))
    }

    /// Take one now. None if the newest holds the same.
    pub fn take(&self) -> db::Result<Option<PointInfo>> {
        let started = Instant::now();
        let mail = left_out();
        let mut points = self.points();
        let taken = Reader::open(&self.db)?.read(|live| points.take(live, &mail, now_ms()))?;
        if let Some(p) = taken {
            log::info!(
                "dbd: restore point {} taken in {:.1} s: {} documents, {} KB for all points",
                p.taken,
                started.elapsed().as_secs_f64(),
                p.docs,
                points.bytes()? >> 10
            );
        }
        Ok(taken)
    }

    /// Take what erased documents left out of every point, and say what it was and which
    /// files to delete ([`db::finish_erasing`]). None if there's nothing.
    pub fn forget(&self) -> db::Result<Option<(db::Leaving, db::Forgotten)>> {
        // First, so a point being taken of the database as it was before is done.
        let mut points = self.points();
        Reader::open(&self.db)?.read(|live| {
            let leaving = live.leaving()?;
            if leaving.is_empty() {
                return Ok(None);
            }
            let forgotten = points.forget(live, &leaving)?;
            Ok(Some((leaving, forgotten)))
        })
    }

    /// The regular check: take one if the newest is [`EVERY`] old (or from a clock
    /// that ran ahead), and prune. Logs what it did.
    pub fn check(&self) {
        let mut looked = self.looked.lock().unwrap_or_else(PoisonError::into_inner);
        if looked.is_some_and(|at| at.elapsed() < EVERY) {
            return;
        }
        let done = (|| {
            let newest = self.points().list()?.first().map(|p| p.taken);
            if newest.is_some_and(|t| (0..EVERY.as_millis() as i64).contains(&(now_ms() - t))) {
                return Ok(());
            }
            *looked = Some(Instant::now());
            if self.take()?.is_some() {
                let gone = self.points().prune(now_ms())?;
                if gone > 0 {
                    log::info!("dbd: deleted {gone} old restore points");
                }
            }
            db::Result::Ok(())
        })();
        if let Err(e) = done {
            log::error!("dbd: restore point: {e}");
        }
    }
}
