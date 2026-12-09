//! The background work going on across the system: sysmond follows
//! [`PATTERN`] and keeps what's running, for the `activity` method.

use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use bus_client::Client;
use protocol::activity::{Activity, ActivityList, PATTERN, STALE_MS};
use protocol::bus::Sender;
use tokio::sync::watch;

/// What's running, and when each was last heard of, oldest first.
#[derive(Default)]
struct Running {
    jobs: Vec<(Activity, Instant)>,
}

impl Running {
    /// Take in `activity`: a new job, news of one, or its end. Whether the list
    /// changed.
    fn hear(&mut self, activity: Activity, now: Instant) -> bool {
        let at = self.jobs.iter().position(|(a, _)| a.service == activity.service && a.id == activity.id);
        match (at, activity.ended) {
            (Some(i), true) => {
                self.jobs.remove(i);
                true
            }
            (None, true) => false,
            (Some(i), false) => {
                let changed = self.jobs[i].0 != activity;
                self.jobs[i] = (activity, now);
                changed
            }
            (None, false) => {
                self.jobs.push((activity, now));
                true
            }
        }
    }

    /// Forget jobs not heard of for [`STALE_MS`]. Whether any were.
    fn prune(&mut self, now: Instant) -> bool {
        let before = self.jobs.len();
        self.jobs.retain(|(_, heard)| now.duration_since(*heard) < Duration::from_millis(STALE_MS));
        self.jobs.len() != before
    }

    fn list(&self) -> ActivityList {
        ActivityList { activities: self.jobs.iter().map(|(a, _)| a.clone()).collect() }
    }
}

/// The current list, kept up to date by [`follow`].
#[derive(Clone)]
pub struct Activities {
    running: Arc<StdMutex<Running>>,
    changed: watch::Sender<ActivityList>,
}

impl Default for Activities {
    fn default() -> Activities {
        Activities { running: Arc::default(), changed: watch::Sender::new(ActivityList::default()) }
    }
}

impl Activities {
    pub fn now(&self) -> ActivityList {
        self.changed.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<ActivityList> {
        self.changed.subscribe()
    }

    fn update(&self, f: impl FnOnce(&mut Running, Instant) -> bool) {
        let mut running = self.running.lock().expect("activities");
        if f(&mut running, Instant::now()) {
            self.changed.send_replace(running.list());
        }
    }

    /// Take in a publication from `from`. A service names itself: what it says in
    /// `service` is replaced by the name it holds, so one can't speak for another.
    pub fn hear(&self, from: Option<&Sender>, mut activity: Activity) {
        if let Some(Sender::Service(name)) = from {
            activity.service = name.clone();
        }
        self.update(|r, now| r.hear(activity, now));
    }
}

/// Subscribe to [`PATTERN`] on `bus` and keep `activities` up to date until the
/// connection closes.
pub async fn follow(bus: &Client, activities: Activities) -> Result<(), String> {
    let mut sub = bus.subscribe(PATTERN).await.map_err(|e| format!("subscribe {PATTERN}: {e:?}"))?;
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        loop {
            tokio::select! {
                p = sub.next() => {
                    let Some(p) = p else { break };
                    match serde_json::from_value::<Activity>(p.data) {
                        Ok(a) => activities.hear(p.from.as_ref(), a),
                        Err(e) => log::debug!("sysmon: ignored an activity on {}: {e}", p.topic),
                    }
                }
                _ = tick.tick() => activities.update(|r, now| r.prune(now)),
            }
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(id: &str, ended: bool) -> Activity {
        Activity { service: "import".into(), id: id.into(), title: id.into(), progress: None, ended }
    }

    #[test]
    fn jobs_come_change_and_go() {
        let mut r = Running::default();
        let t = Instant::now();
        assert!(r.hear(job("a", false), t));
        assert!(r.hear(job("b", false), t));
        assert!(!r.hear(job("a", false), t), "nothing new");
        let mut more = job("a", false);
        more.title = "A".into();
        assert!(r.hear(more, t));
        assert_eq!(r.list().activities.iter().map(|a| a.title.as_str()).collect::<Vec<_>>(), ["A", "b"]);
        assert!(r.hear(job("a", true), t));
        assert!(!r.hear(job("zz", true), t), "never heard of");
        assert_eq!(r.list().activities.len(), 1);
        assert!(r.prune(t + Duration::from_millis(STALE_MS)));
        assert!(r.list().activities.is_empty());
    }
}
