//! The `sysmon` service: how busy the device is, from `/proc` and `/sys`
//! ([`reading::ProcFs`]) or, for development and tests, a pretend device
//! ([`fake`]).
//!
//! sysmond reads only while asked, but for a line about GPU memory in the log once a
//! minute ([`gpu_line`]). Following the `battery` reads that alone, when the kernel says
//! it changed or once a minute ([`battery`]). A `watch` gets a sample at once, then one every
//! [`INTERVAL_MS`] while it stays open; with no watchers the timer stops. Rates
//! need two readings, so a first ask with no recent reading reads twice,
//! [`FIRST_GAP`] apart. Several watchers share each reading, each getting its own
//! view of the processes.

pub mod activity;
pub mod battery;
pub mod fake;
pub mod gpu_line;
pub mod parse;
pub mod reading;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bus_client::{Client, Incoming};
use protocol::BusError;
use protocol::db::{self, LoadResult};
use protocol::sysmon::{BatteryStatus, INTERVAL_MS, Sample, SampleParams, method};
use serde_json::Value;
use tokio::sync::{Mutex, Notify};

use bus_client::service::bad_request;
use reading::{ProcFs, Reading};

/// How far apart the two readings of a first sample are.
pub const FIRST_GAP: Duration = Duration::from_millis(300);

/// A reading younger than this is too close to measure rates from: the last
/// sample is answered again instead.
const FRESH: f64 = 0.5;

/// Older than this, the last reading is too old to measure from. Longer than the desktop
/// widget waits between asking (5 s), so its rates cover all of the time and not the last
/// [`FIRST_GAP`] of it, and each sample takes it one reading and not two.
const STALE: f64 = 12.0;

/// How long dbd has to say how busy it is before a sample goes without it.
const DB_PATIENCE: Duration = Duration::from_millis(250);

/// Error code: the device's counters can't be read (no `/proc`).
pub const UNAVAILABLE: &str = "unavailable";

/// Where readings come from.
pub enum Source {
    Proc(ProcFs),
    Fake(Box<std::sync::Mutex<fake::Fake>>),
}

impl Source {
    fn read(&self, at: f64, processes: bool) -> Result<Reading, String> {
        match self {
            Source::Proc(fs) => fs.read(at, processes),
            Source::Fake(f) => Ok(f.lock().unwrap().read(at, processes)),
        }
    }

    fn battery(&self) -> BatteryStatus {
        let battery = match self {
            Source::Proc(fs) => fs.battery(),
            Source::Fake(f) => f.lock().unwrap().battery(),
        };
        BatteryStatus { battery }
    }
}

struct Last {
    reading: Reading,
    /// The sample that reading made, with every process (if read).
    sample: Option<Sample>,
}

/// Takes readings and keeps the last one.
pub struct Monitor {
    source: Source,
    epoch: Instant,
    last: Mutex<Option<Last>>,
}

impl Monitor {
    pub fn new(source: Source) -> Monitor {
        Monitor { source, epoch: Instant::now(), last: Mutex::new(None) }
    }

    fn now(&self) -> f64 {
        self.epoch.elapsed().as_secs_f64()
    }

    /// A reading of its own, with every process, apart from the ones samples are made
    /// from: for sizes, which need no reading before it.
    pub fn reading(&self) -> Result<Reading, String> {
        self.source.read(self.now(), true)
    }

    /// The battery now, read apart from the samples.
    pub fn battery(&self) -> BatteryStatus {
        self.source.battery()
    }

    /// [`Source::read`], and what dbd says of itself (a pretend device has its own).
    async fn read(&self, bus: &Client, processes: bool) -> Result<Reading, BusError> {
        let unavailable = |e: String| BusError { code: UNAVAILABLE.into(), message: e };
        let mut reading = self.source.read(self.now(), processes).map_err(unavailable)?;
        if matches!(self.source, Source::Proc(_)) {
            reading.database = database(bus).await;
        }
        Ok(reading)
    }

    /// A sample with every process if `processes`: from the last reading to a new
    /// one, or the last sample again if it's only just been made.
    pub async fn measure(&self, bus: &Client, processes: bool) -> Result<Sample, BusError> {
        let mut last = self.last.lock().await;
        let usable = |l: &Last| processes <= l.reading.processes.is_some();
        if let Some(l) = last.as_ref().filter(|l| usable(l)) {
            let age = self.now() - l.reading.at;
            if age < FRESH
                && let Some(s) = &l.sample
            {
                return Ok(s.clone());
            }
        }
        let base = match last.take().filter(|l| usable(l) && self.now() - l.reading.at < STALE) {
            Some(l) => l.reading,
            None => {
                let first = self.read(bus, processes).await?;
                tokio::time::sleep(FIRST_GAP).await;
                first
            }
        };
        let reading = self.read(bus, processes).await?;
        let sample = reading::sample(&base, &reading);
        *last = Some(Last { reading, sample: Some(sample.clone()) });
        Ok(sample)
    }
}

/// A watch: its request id and what it asked for.
struct Watcher {
    id: u64,
    params: SampleParams,
}

/// Serve `monitor` on `bus`, which must already have claimed `sysmon`.
pub async fn serve(bus: Client, monitor: Monitor) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    let monitor = Arc::new(monitor);
    let activities = activity::Activities::default();
    activity::follow(&bus, activities.clone()).await?;
    let followers: Arc<std::sync::Mutex<HashMap<u64, tokio::task::AbortHandle>>> = Arc::default();
    let watchers: Arc<Mutex<Vec<Watcher>>> = Arc::default();
    let wake = Arc::new(Notify::new());
    let ticker = {
        let (bus, monitor, watchers, wake) = (bus.clone(), monitor.clone(), watchers.clone(), wake.clone());
        tokio::spawn(async move {
            loop {
                let processes = {
                    let w = watchers.lock().await;
                    if w.is_empty() { None } else { Some(w.iter().any(|w| w.params.processes > 0)) }
                };
                let Some(processes) = processes else {
                    wake.notified().await;
                    continue;
                };
                tokio::time::sleep(Duration::from_millis(INTERVAL_MS)).await;
                let Ok(full) = monitor.measure(&bus, processes).await else { continue };
                // A watcher whose stream fails (the app went away) is dropped.
                let mut gone = Vec::new();
                for w in watchers.lock().await.iter() {
                    if bus.stream(w.id, to_value(&reading::view(&full, &w.params))).await.is_err() {
                        gone.push(w.id);
                    }
                }
                watchers.lock().await.retain(|w| !gone.contains(&w.id));
            }
        })
    };
    let gpu_line = {
        let (bus, monitor) = (bus.clone(), monitor.clone());
        tokio::spawn(async move { gpu_line::keep(bus, &monitor).await })
    };
    while let Some(incoming) = requests.next().await {
        match incoming {
            Incoming::Request { id, method, stream, .. } if method == method::ACTIVITY => {
                if stream {
                    let task =
                        tokio::spawn(follow_activity(bus.clone(), activities.clone(), id, followers.clone()));
                    followers.lock().expect("followers").insert(id, task.abort_handle());
                } else {
                    let _ = bus
                        .respond(id, Ok(serde_json::to_value(activities.now()).expect("serializes")))
                        .await;
                }
            }
            Incoming::Request { id, method, stream, .. } if method == method::BATTERY => {
                if stream {
                    let task =
                        tokio::spawn(follow_battery(bus.clone(), monitor.clone(), id, followers.clone()));
                    followers.lock().expect("followers").insert(id, task.abort_handle());
                } else {
                    let now = serde_json::to_value(monitor.battery()).expect("serializes");
                    let _ = bus.respond(id, Ok(now)).await;
                }
            }
            Incoming::Request { id, method, params, stream, .. } => {
                let (bus, monitor, watchers, wake) =
                    (bus.clone(), monitor.clone(), watchers.clone(), wake.clone());
                tokio::spawn(async move {
                    let params = match parse(params) {
                        Ok(p) => p,
                        Err(e) => return drop(bus.respond(id, Err(e)).await),
                    };
                    match (method.as_str(), stream) {
                        (method::SAMPLE, _) => {
                            let answer = monitor.measure(&bus, params.processes > 0).await;
                            let _ =
                                bus.respond(id, answer.map(|s| to_value(&reading::view(&s, &params)))).await;
                        }
                        (method::WATCH, true) => match monitor.measure(&bus, params.processes > 0).await {
                            Ok(full) => {
                                let _ = bus.stream(id, to_value(&reading::view(&full, &params))).await;
                                watchers.lock().await.push(Watcher { id, params });
                                wake.notify_one();
                            }
                            Err(e) => drop(bus.respond(id, Err(e)).await),
                        },
                        (method::WATCH, false) => {
                            let e = bad_request("watch must be sent as a streamed request");
                            let _ = bus.respond(id, Err(e)).await;
                        }
                        (other, _) => {
                            let _ = bus
                                .respond(id, Err(bad_request(format!("sysmon has no method {other:?}"))))
                                .await;
                        }
                    }
                });
            }
            Incoming::Cancel { id } => {
                watchers.lock().await.retain(|w| w.id != id);
                if let Some(task) = followers.lock().expect("followers").remove(&id) {
                    task.abort();
                }
            }
        }
    }
    ticker.abort();
    gpu_line.abort();
    Ok(())
}

/// The least time between two parts of an `activity` stream.
const ACTIVITY_EVERY: Duration = Duration::from_millis(protocol::activity::EVERY_MS);

/// Send the activity list to streamed request `id`: now, then as it changes (at
/// most every [`ACTIVITY_EVERY`]), until the requester goes.
async fn follow_activity(
    bus: Client,
    activities: activity::Activities,
    id: u64,
    followers: Arc<std::sync::Mutex<HashMap<u64, tokio::task::AbortHandle>>>,
) {
    let mut changes = activities.subscribe();
    loop {
        let now = serde_json::to_value(changes.borrow_and_update().clone()).expect("serializes");
        if bus.stream(id, now).await.is_err() {
            break;
        }
        tokio::time::sleep(ACTIVITY_EVERY).await;
        if changes.changed().await.is_err() {
            break;
        }
    }
    followers.lock().expect("followers").remove(&id);
}

/// Send the battery to streamed request `id`: now, then as it changes, until the
/// requester goes.
async fn follow_battery(
    bus: Client,
    monitor: Arc<Monitor>,
    id: u64,
    followers: Arc<std::sync::Mutex<HashMap<u64, tokio::task::AbortHandle>>>,
) {
    let mut changes = battery::Changes::new();
    let mut told = None;
    loop {
        let now = monitor.battery();
        if told != Some(now) {
            if bus.stream(id, serde_json::to_value(now).expect("serializes")).await.is_err() {
                break;
            }
            told = Some(now);
        }
        changes.next(now.battery.is_some()).await;
    }
    followers.lock().expect("followers").remove(&id);
}

/// What dbd says it has done so far; None if it isn't there or doesn't answer in time.
async fn database(bus: &Client) -> Option<LoadResult> {
    let answer = bus.request_timeout(db::SERVICE, db::method::LOAD, Value::Null, DB_PATIENCE).await.ok()?;
    serde_json::from_value(answer).ok()
}

fn parse(params: Value) -> Result<SampleParams, BusError> {
    if params.is_null() {
        return Ok(SampleParams::default());
    }
    serde_json::from_value(params).map_err(|e| bad_request(format!("bad params: {e}")))
}

fn to_value(s: &Sample) -> Value {
    serde_json::to_value(s).expect("samples serialize")
}
