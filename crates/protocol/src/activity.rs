//! Background work going on across the system, for the Activity tab of the
//! Activity Monitor.
//!
//! A service doing slow work an app asked for (an import, a sync, loading web
//! pictures) publishes an [`Activity`] on `activity.<service>` when it starts,
//! as it goes (throttled, see [`EVERY_MS`]), and with `ended` set when it stops.
//! Only services and tools may publish there: apps may use only topics under
//! `app.<id>`. sysmond follows `activity.*` and hands the current list to apps
//! with the `service:sysmon` grant (see [`crate::sysmon::method::ACTIVITY`]).
//!
//! This is for showing, not controlling: there's no way to cancel from here.

use serde::{Deserialize, Serialize};

use crate::progress::Progress;

/// Activities are published on `activity.<service>`.
pub const TOPIC_PREFIX: &str = "activity";

/// The pattern sysmond subscribes to.
pub const PATTERN: &str = "activity.*";

/// The least time between two publications of one activity's progress.
pub const EVERY_MS: u64 = 250;

/// An activity sysmond forgets when it hears nothing of it for this long, in case
/// its service went away without saying it ended.
pub const STALE_MS: u64 = 10 * 60 * 1000;

/// The topic `service` publishes its activities on.
pub fn topic(service: &str) -> String {
    format!("{TOPIC_PREFIX}.{service}")
}

/// One piece of background work.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Activity {
    /// The service doing it, as it claims itself on the bus (`import`, `mail`).
    pub service: String,
    /// Which of the service's jobs it is; unique within the service.
    pub id: String,
    /// What it is, for people: "Importing from Photos share".
    pub title: String,
    /// How far it has got, when the service knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<Progress>,
    /// Set on the last publication, when the work stops (done, failed or
    /// cancelled).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ended: bool,
}

/// What sysmond's `activity` method sends: everything running now.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ActivityList {
    /// Oldest first.
    pub activities: Vec<Activity>,
}
