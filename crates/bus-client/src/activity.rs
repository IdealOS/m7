//! Publishing background work for the Activity Monitor (see
//! [`protocol::activity`]).
//!
//! A service whose work already shows in a [`watch`] channel hands the receiver
//! to [`follow`] with a function saying, from a status, whether work is going on
//! and how far it has got. [`follow`] publishes when the work starts, as it goes
//! (at most every [`EVERY_MS`]), and when it stops.

use std::time::Duration;

use protocol::activity::{Activity, EVERY_MS, topic};
use protocol::progress::Progress;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::Client;

/// Work going on, as a [`follow`] function sees it in a status.
#[derive(Debug, Clone, PartialEq)]
pub struct Work {
    pub title: String,
    pub progress: Option<Progress>,
}

impl Work {
    pub fn new(title: impl Into<String>, progress: Option<Progress>) -> Work {
        Work { title: title.into(), progress }
    }
}

/// Publish `activity` on its service's topic. A failed publish (the bus went)
/// is only logged: nobody's work should stop because nobody's watching.
pub async fn publish(bus: &Client, activity: &Activity) {
    let data = serde_json::to_value(activity).expect("activities serialize");
    if let Err(e) = bus.publish(&topic(&activity.service), data).await {
        log::debug!("activity: couldn't publish {}: {e:?}", activity.id);
    }
}

/// Follow `status` and publish job `id` of `service` as `see` finds work in it:
/// when it starts, as it changes, and ended when it stops or the sender goes.
/// The task runs until the sender is dropped.
pub fn follow<T, F>(
    bus: Client,
    service: &str,
    id: &str,
    mut status: watch::Receiver<T>,
    see: F,
) -> JoinHandle<()>
where
    T: Send + Sync + 'static,
    F: Fn(&T) -> Option<Work> + Send + 'static,
{
    let (service, id) = (service.to_owned(), id.to_owned());
    tokio::spawn(async move {
        let mut told: Option<Work> = None;
        loop {
            let now = see(&status.borrow_and_update());
            if now != told {
                let activity = match &now {
                    Some(w) => Activity {
                        service: service.clone(),
                        id: id.clone(),
                        title: w.title.clone(),
                        progress: w.progress.clone(),
                        ended: false,
                    },
                    None => {
                        let last = told.take().expect("something was told");
                        Activity {
                            service: service.clone(),
                            id: id.clone(),
                            title: last.title,
                            progress: last.progress,
                            ended: true,
                        }
                    }
                };
                publish(&bus, &activity).await;
                // The start and the end go out at once; progress waits a little.
                if now.is_some() && told.is_some() {
                    tokio::time::sleep(Duration::from_millis(EVERY_MS)).await;
                }
                told = now;
            }
            if status.changed().await.is_err() {
                break;
            }
        }
        if let Some(last) = told {
            let ended = Activity { service, id, title: last.title, progress: last.progress, ended: true };
            publish(&bus, &ended).await;
        }
    })
}
