//! Reads on connections of their own, so a slow one (or the store's thread, busy
//! with a write or upkeep) doesn't hold up the rest.
//!
//! What a read is answered from is as it would be on the store's thread:
//! - It waits for the writes sent before it ([`Writes`]), so a client that writes
//!   and then reads, without waiting for an answer in between, reads what it wrote.
//!   A change of grants counts as a write.
//! - It runs in one transaction, so the database it's checked against (may this app
//!   read this document?) is the one it's answered from.
//! - The same code checks and answers it; only the connection differs, and that one
//!   can't write.
//!
//! Reads that go through every document of a type ([`SCANS`]) run one at a time, on
//! the first reader, which leaves the other for the quick ones.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use db::{Blobs, Store};
use protocol::db::method;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::load::Load;
use crate::{Grants, Job, SlowJob, Worker, err};

/// How many reads run at once.
pub(crate) const READERS: usize = 2;

/// Reads waiting, past which requests are left on the bus.
const WAITING: usize = 256;

/// How long without a read before what reads took is given back to the system:
/// long enough that it isn't done between the reads of one app starting.
const QUIET: Duration = if cfg!(test) { Duration::from_millis(50) } else { Duration::from_secs(5) };

/// The methods that change nothing, besides `get_blob` and `watch`. Those of upkeep
/// (`restore_points`, `sync_outgoing`) stay with the store's thread.
const READS: &[&str] = &[
    method::GET,
    method::SQL,
    method::QUERY,
    method::SEARCH,
    method::FIND,
    method::HISTORY,
    method::AT,
    method::DIFF,
    method::CHANGES,
    method::TIMELINE,
    method::DELETED,
    method::LINKS,
    method::TYPES,
    method::SCHEMAS,
    method::STATS,
    method::USAGE,
    method::BLOB_INFO,
    method::MISSING_BLOBS,
    method::CACHE_USAGE,
];

/// The reads that may go through all there is.
const SCANS: &[&str] =
    &[method::USAGE, method::STATS, method::TYPES, method::SQL, method::TIMELINE, method::DELETED];

/// Methods of the store's thread that change no document a read could ask for, so
/// reads needn't wait for them.
const UPKEEP: &[&str] = &[
    method::RESTORE_POINTS,
    method::TAKE_RESTORE_POINT,
    method::COMPACT,
    method::VACUUM,
    method::BODIES,
    method::SYNC_TYPES,
    method::SYNC_OUTGOING,
    method::SYNC_SENT,
];

pub(crate) fn is_read(method: &str) -> bool {
    READS.contains(&method)
}

/// Whether reads sent after `job` wait for it. A method nobody knows counts.
pub(crate) fn is_write(job: &Job) -> bool {
    match job {
        Job::Call { method, .. } => !is_read(method) && !UPKEEP.contains(&method.as_str()),
        Job::Grants(_) | Job::AddBlob { .. } => true,
        _ => false,
    }
}

/// How many writes have been sent to the store's thread, and how many it has done.
/// It does them in the order they're sent, so once it has done as many as had been
/// sent when a read came, it has done all of those.
#[derive(Default)]
pub(crate) struct Writes {
    sent: AtomicU64,
    done: Mutex<u64>,
    more: Condvar,
}

impl Writes {
    /// Before the write goes into the queue.
    pub(crate) fn sent(&self) {
        self.sent.fetch_add(1, Ordering::SeqCst);
    }

    pub(crate) fn done(&self) {
        let mut done = lock(&self.done);
        *done = done.saturating_add(1);
        self.more.notify_all();
    }

    /// There will be no more: nothing waits from now on.
    pub(crate) fn end(&self) {
        *lock(&self.done) = u64::MAX;
        self.more.notify_all();
    }

    fn wait_for(&self, sent: u64) {
        let done = lock(&self.done);
        drop(self.more.wait_while(done, |done| *done < sent).unwrap_or_else(PoisonError::into_inner));
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A read waiting its turn.
struct Read {
    job: Job,
    came: Instant,
    /// The writes sent before it.
    after: u64,
    _room: OwnedSemaphorePermit,
}

#[derive(Default)]
struct Queue {
    reads: VecDeque<Read>,
    ended: bool,
}

/// A reader's connection, and the [`Readers::statistics`] it was opened under.
type Slot = Option<(u64, Worker)>;

/// What the readers share with each other and the store's thread.
pub(crate) struct Readers {
    path: PathBuf,
    blobs: Arc<Blobs>,
    writes: Arc<Writes>,
    load: Arc<Load>,
    grants: Mutex<Arc<Grants>>,
    queue: Mutex<Queue>,
    came: Condvar,
    room: Arc<Semaphore>,
    /// Each reader's connection, held while it reads.
    slots: [Mutex<Slot>; READERS],
    /// Goes up when query statistics are gathered: a connection plans its queries
    /// with those there were when it opened.
    statistics: AtomicU64,
    /// Whether anything was read since memory was last given back.
    used: AtomicBool,
}

impl Readers {
    /// The latest grants, from the store's thread.
    pub(crate) fn set_grants(&self, grants: &Grants) {
        *lock(&self.grants) = Arc::new(grants.clone());
    }

    /// Query statistics have changed, so connections open again for their next read.
    pub(crate) fn new_statistics(&self) {
        self.statistics.fetch_add(1, Ordering::SeqCst);
    }

    /// Close every connection once its read is done, and keep them closed until the
    /// result is dropped: vacuuming needs the file to itself.
    pub(crate) fn close(&self) -> Vec<MutexGuard<'_, Slot>> {
        self.slots
            .iter()
            .map(|slot| {
                let mut slot = lock(slot);
                *slot = None;
                slot
            })
            .collect()
    }

    /// Reader `n`'s thread, until the readers end.
    fn run(&self, n: usize) {
        while let Some(read) = self.next(n == 0) {
            self.writes.wait_for(read.after);
            // Only now: a change of grants is one of those writes.
            let grants = lock(&self.grants).clone();
            let mut slot = lock(&self.slots[n]);
            let _slow = SlowJob::start(&read.job, read.came);
            self.load.count(&read.job);
            let _working = self.load.readers[n].work();
            self.answer(&mut slot, read.job, &grants);
            self.used.store(true, Ordering::SeqCst);
        }
    }

    /// The first read waiting, or without `scans` the first that isn't one.
    fn next(&self, scans: bool) -> Option<Read> {
        let mut queue = lock(&self.queue);
        loop {
            let at = queue.reads.iter().position(|r| {
                scans || !matches!(&r.job, Job::Call { method, .. } if SCANS.contains(&method.as_str()))
            });
            if let Some(read) = at.and_then(|at| queue.reads.remove(at)) {
                return Some(read);
            }
            if queue.ended {
                return None;
            }
            if !self.used.load(Ordering::SeqCst) {
                queue = self.came.wait(queue).unwrap_or_else(PoisonError::into_inner);
                continue;
            }
            let (q, wait) = self.came.wait_timeout(queue, QUIET).unwrap_or_else(PoisonError::into_inner);
            queue = q;
            if wait.timed_out() && queue.reads.is_empty() && self.used.swap(false, Ordering::SeqCst) {
                // Not with the queue held: reads go on coming meanwhile.
                drop(queue);
                let began = Instant::now();
                bus_client::service::trim_memory();
                log::debug!("dbd: gave memory back in {:?}", began.elapsed());
                queue = lock(&self.queue);
            }
        }
    }

    fn answer(&self, slot: &mut Slot, job: Job, grants: &Grants) {
        let began = self.begin(slot);
        match job {
            Job::Call { caller, method, params, reply } => {
                let _ = reply.send(began.and_then(|w| w.read(&caller, grants, &method, params)));
            }
            Job::GetBlob { hash, caller, reply } => {
                let _ = reply.send(began.and_then(|w| w.get_blob(&hash, &caller, grants)));
            }
            _ => unreachable!("only reads are sent here"),
        }
        // One that can't end its transaction would go on reading what's there now.
        if slot.as_ref().is_some_and(|(_, w)| w.store.end_read().is_err()) {
            *slot = None;
        }
    }

    /// The slot's connection, opened if need be, in a transaction.
    fn begin<'a>(&self, slot: &'a mut Slot) -> Result<&'a mut Worker, protocol::BusError> {
        let statistics = self.statistics.load(Ordering::SeqCst);
        if slot.as_ref().is_none_or(|(s, _)| *s != statistics) {
            *slot = None;
            let store = Store::open_reader(&self.path).map_err(err)?;
            *slot = Some((
                statistics,
                Worker {
                    store,
                    points: None,
                    blobs: self.blobs.clone(),
                    readers: None,
                    bodies: Arc::default(),
                    erasing: Arc::default(),
                    thinned: 0,
                },
            ));
        }
        let (_, w) = slot.as_mut().expect("just opened");
        w.store.begin_read().map_err(err)?;
        Ok(w)
    }
}

/// The reader threads. They end once this is dropped and what was waiting is
/// answered.
pub(crate) struct Pool {
    pub(crate) readers: Arc<Readers>,
    threads: Vec<JoinHandle<()>>,
}

impl Pool {
    /// Readers of the database at `path`; fails if it can't be opened again.
    pub(crate) fn start(
        path: PathBuf,
        blobs: Arc<Blobs>,
        writes: Arc<Writes>,
        load: Arc<Load>,
    ) -> Result<Pool, String> {
        Store::open_reader(&path).map_err(|e| e.to_string())?;
        let readers = Arc::new(Readers {
            path,
            blobs,
            writes,
            load,
            grants: Mutex::default(),
            queue: Mutex::default(),
            came: Condvar::new(),
            room: Arc::new(Semaphore::new(WAITING)),
            slots: Default::default(),
            statistics: AtomicU64::new(0),
            used: AtomicBool::new(false),
        });
        let mut pool = Pool { readers, threads: Vec::new() };
        for n in 0..READERS {
            let readers = pool.readers.clone();
            let thread = std::thread::Builder::new().name(format!("read {n}")).spawn(move || readers.run(n));
            pool.threads.push(thread.map_err(|e| e.to_string())?);
        }
        Ok(pool)
    }

    /// Answer `job`, a read, after the writes sent so far.
    pub(crate) async fn send(&self, job: Job) {
        let r = &self.readers;
        let (came, after) = (Instant::now(), r.writes.sent.load(Ordering::SeqCst));
        let room = r.room.clone().acquire_owned().await.expect("never closed");
        lock(&r.queue).reads.push_back(Read { job, came, after, _room: room });
        // All: the one woken might be the one that leaves scans.
        r.came.notify_all();
    }

    /// How many reads are waiting their turn.
    pub(crate) fn waiting(&self) -> usize {
        lock(&self.readers.queue).reads.len()
    }

    /// Wait for the threads to answer what's waiting and end.
    pub(crate) fn finish(mut self) {
        self.end();
        for t in std::mem::take(&mut self.threads) {
            let _ = t.join();
        }
    }

    fn end(&self) {
        self.readers.writes.end();
        lock(&self.readers.queue).ended = true;
        self.readers.came.notify_all();
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether `is` comes true within ten seconds.
    fn soon(is: impl Fn() -> bool) -> bool {
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until {
            if is() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    #[tokio::test]
    async fn memory_goes_back_once_the_reads_stop_and_reads_still_answer() {
        let dir = std::env::temp_dir().join(format!("dbd-readers-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("moxon.db");
        let _store = Store::open(&path).unwrap();
        let blobs = Arc::new(Blobs::new(dir.join("blobs")).unwrap());
        let pool = Pool::start(path, blobs, Arc::default(), Arc::default()).unwrap();
        for _ in 0..2 {
            let (reply, answer) = tokio::sync::oneshot::channel();
            pool.send(Job::Call {
                caller: crate::Caller::System("test".into()),
                method: method::TYPES.into(),
                params: serde_json::json!({}),
                reply,
            })
            .await;
            assert!(answer.await.unwrap().is_ok());
            assert!(soon(|| !pool.readers.used.load(Ordering::SeqCst)), "never quiet");
        }
        pool.finish();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
