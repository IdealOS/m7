//! How much CPU work a phase of getting a frame ready took. Apart from
//! [`crate::stats`], which reports it, so that the phases that count it (styles,
//! layout) need nothing else of the statistics.

use std::time::Duration;

/// The CPU work of one phase of getting a frame ready (computing styles, laying out,
/// building the draw list), added up over many runs: how long it took, how many
/// times it ran, and how many nodes it went through. Each phase leaves out the
/// time of the others it sets off (layout measuring text asks for styles), so
/// phases add up rather than overlap.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Work {
    pub time: Duration,
    pub runs: u32,
    pub nodes: usize,
}

impl Work {
    /// One more run that took `time` and went through `nodes` nodes.
    pub fn add(&mut self, time: Duration, nodes: usize) {
        self.time += time;
        self.runs += 1;
        self.nodes += nodes;
    }

    /// The two added together.
    pub fn plus(self, o: Work) -> Work {
        Work { time: self.time + o.time, runs: self.runs + o.runs, nodes: self.nodes + o.nodes }
    }

    /// e.g. `3× 1.24 ms 4120 nodes`, or `-` if it never ran.
    pub fn summary(&self) -> String {
        if self.runs == 0 {
            return "-".into();
        }
        format!("{}× {:.2} ms {} nodes", self.runs, self.time.as_secs_f64() * 1000.0, self.nodes)
    }
}
