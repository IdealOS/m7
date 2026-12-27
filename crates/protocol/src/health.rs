//! `health`: the one request every service answers, the same way, so that
//! `osctl health` can ask each of them whether it is well.
//!
//! The answer comes from the service's bus connection itself (bus-client, once a
//! service says who it is), not from the service's own code. That makes what it
//! says precise: an answer means the process is alive and reading the bus;
//! `waiting` and `waiting_ms` say whether its own code is taking the requests it
//! is sent; and no answer at all means the process is stuck or busy outright.
//! A service has nothing to write for it, and can't get it wrong.

use serde::{Deserialize, Serialize};

/// The request's method. It takes no params; the answer is a [`Health`].
pub const METHOD: &str = "health";

/// How a service is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Health {
    /// The program serving, such as `maild`.
    pub program: String,
    /// The build it is from: idealos's version and the commit ([`crate::build`]).
    pub version: String,
    pub commit: String,
    pub pid: u32,
    /// How long it has been connected to the bus, in ms.
    pub uptime_ms: u64,
    /// Requests it has been sent and hasn't taken up yet.
    pub waiting: u32,
    /// How long it has taken none of them, in ms: 0 with none waiting. Seconds
    /// here mean the service is stuck on something, or far behind.
    pub waiting_ms: u64,
    /// The memory it holds, in kB, where that can be read (Linux).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rss_kb: Option<u64>,
}
