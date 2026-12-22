//! A WebAssembly app's workers: threads that run its jobs, so that it can use every
//! core.
//!
//! WebAssembly components can't start threads, so app-host does it for them, as a
//! browser does with web workers. A worker is another instance of the app's own
//! component, with its own memory, on its own thread. It runs the app's `work`: a
//! job's bytes in, its answer's bytes out. It can't reach the bus, or anything else
//! an app can but its log. Any worker may take any job, first come, first served.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use tokio::sync::oneshot;

use crate::wasm::{Shared, WorkerInstance};

/// How far workers step back for everything else (as `nice` says it). They'd
/// otherwise take turns with the compositor, whose frames would be late: with four
/// busy on a Pi 4, moving another window dropped from 60 frames a second to 46.
/// Whatever nobody else uses is still theirs.
const NICE: i32 = 10;

/// A job's answer, or why there's none.
pub(crate) type Answer = Result<Vec<u8>, String>;

struct Job {
    bytes: Vec<u8>,
    /// Closed once the app has cancelled the job.
    answer: oneshot::Sender<Answer>,
}

/// An app's workers. They're started as there are jobs for them, up to one for each
/// core, and then wait for more. Dropping this ends each after the job it's at.
pub(crate) struct Workers {
    shared: Arc<Shared>,
    queue: Arc<(Mutex<Queue>, Condvar)>,
    most: usize,
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    started: usize,
    /// Of those, how many are waiting for a job.
    idle: usize,
    done: bool,
}

impl Workers {
    pub fn new(shared: Arc<Shared>) -> Workers {
        let most = std::thread::available_parallelism().map_or(1, |n| n.get());
        Workers { shared, queue: Default::default(), most }
    }

    /// How many jobs can run at once.
    pub fn most(&self) -> usize {
        self.most
    }

    /// Have a worker do job `bytes`. Dropping the receiver cancels it, unless it's
    /// already being done.
    pub fn run(&self, bytes: Vec<u8>) -> oneshot::Receiver<Answer> {
        let (answer, done) = oneshot::channel();
        let mut q = lock(&self.queue.0);
        q.jobs.push_back(Job { bytes, answer });
        if q.jobs.len() > q.idle && q.started < self.most {
            let (shared, queue) = (self.shared.clone(), self.queue.clone());
            let name = format!("worker-{}", q.started);
            match std::thread::Builder::new().name(name).spawn(move || work(&shared, &queue)) {
                Ok(_) => q.started += 1,
                Err(e) => {
                    log::warn!("starting a worker: {e}");
                    // With no worker at all, nobody would ever get to it.
                    if q.started == 0 {
                        for job in q.jobs.drain(..) {
                            let _ = job.answer.send(Err(format!("no worker would start: {e}")));
                        }
                    }
                }
            }
        }
        self.queue.1.notify_one();
        done
    }
}

impl Drop for Workers {
    fn drop(&mut self) {
        let mut q = lock(&self.queue.0);
        q.done = true;
        q.jobs.clear();
        self.queue.1.notify_all();
    }
}

/// What a worker's thread does.
fn work(shared: &Arc<Shared>, queue: &(Mutex<Queue>, Condvar)) {
    if let Err(e) = step_back() {
        log::warn!("a worker's priority: {e}");
    }
    // Made for the first job, and again after one that broke it.
    let mut instance: Option<WorkerInstance> = None;
    while let Some(job) = next(queue) {
        if job.answer.is_closed() {
            continue;
        }
        let answer = match &mut instance {
            Some(i) => i.work(&job.bytes),
            None => WorkerInstance::start(shared).and_then(|i| instance.insert(i).work(&job.bytes)),
        };
        if answer.is_err() {
            // A trap: an instance can't be called again after one.
            instance = None;
        }
        let _ = job.answer.send(answer);
    }
}

/// Lower this thread's priority. Linux has one for each thread; elsewhere it's the
/// whole process's, so it's left alone.
fn step_back() -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    // SAFETY: setpriority(2) takes only numbers; 0 is this thread.
    if unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, NICE) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    #[cfg(not(target_os = "linux"))]
    let _ = NICE;
    Ok(())
}

/// The next job, once there is one; none when the app has ended.
fn next((queue, changed): &(Mutex<Queue>, Condvar)) -> Option<Job> {
    let mut q = lock(queue);
    loop {
        if q.done {
            return None;
        }
        if let Some(job) = q.jobs.pop_front() {
            return Some(job);
        }
        q.idle += 1;
        q = changed.wait(q).unwrap_or_else(|e| e.into_inner());
        q.idle -= 1;
    }
}

fn lock(queue: &Mutex<Queue>) -> MutexGuard<'_, Queue> {
    queue.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// Only the worker's own thread: the app's keeps up with its window.
    #[test]
    fn a_worker_steps_back_alone() {
        // SAFETY: getpriority(2) takes only numbers.
        let nice = || unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
        let before = nice();
        let theirs = std::thread::spawn(move || step_back().map(|()| nice())).join().unwrap();
        assert_eq!(theirs.unwrap(), NICE);
        assert_eq!(nice(), before);
    }
}
