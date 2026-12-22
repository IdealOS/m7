//! The line about GPU memory in the session's log, once a minute, so memory that
//! grows over hours shows afterwards with nothing on screen watching it.
//!
//! It's sysmond that writes it, as the only one that can put both counts on a line:
//! the kernel's for every process, which it reads, and the compositor's of what it
//! holds and for what, which anyone may ask. The compositor answers from what it last
//! counted, so being asked draws nothing and wakes no display.

use std::time::Duration;

use bus_client::Client;
use protocol::scene::{CompositorGpuMemory, SERVICE as COMPOSITOR, method::GPU_MEMORY};
use serde_json::Value;

use crate::Monitor;
use crate::reading::{Reading, gpu_memory, process_gpu_memory};

/// How often the line is written.
pub const EVERY: Duration = Duration::from_secs(60);

/// How long the compositor has to answer before the line goes without it.
const PATIENCE: Duration = Duration::from_secs(5);

/// Processes named: those with the most.
const NAMED: usize = 3;

/// Write the line every [`EVERY`], for good.
pub async fn keep(bus: Client, monitor: &Monitor) {
    loop {
        tokio::time::sleep(EVERY).await;
        if let Some(line) = now(&bus, monitor).await {
            log::info!("sysmond: {line}");
        }
    }
}

/// The line as of now, or None if neither the kernel nor the compositor says anything.
pub async fn now(bus: &Client, monitor: &Monitor) -> Option<String> {
    let reading = monitor.reading().ok()?;
    let asked = tokio::time::timeout(PATIENCE, bus.request(COMPOSITOR, GPU_MEMORY, Value::Null));
    let held = asked.await.ok().and_then(Result::ok).and_then(|v| serde_json::from_value(v).ok());
    line(&reading, held.as_ref())
}

fn line(r: &Reading, held: Option<&CompositorGpuMemory>) -> Option<String> {
    let processes = r.processes.as_deref().unwrap_or_default();
    let total = gpu_memory(processes);
    if total.is_none() && held.is_none() {
        return None;
    }
    let mut out = match total {
        Some(t) if t.at_least == t.at_most => format!("gpu memory {} MB", mb(t.at_least)),
        Some(t) => format!("gpu memory {}-{} MB", mb(t.at_least), mb(t.at_most)),
        None => "gpu memory not measured".to_owned(),
    };
    let mut most: Vec<(&str, u64)> = processes
        .iter()
        .filter_map(|p| Some((p.app.as_deref().unwrap_or(&p.name), process_gpu_memory(p)?.total)))
        .filter(|(_, bytes)| *bytes > 0)
        .collect();
    most.sort_by_key(|&(_, bytes)| std::cmp::Reverse(bytes));
    if !most.is_empty() {
        let named: Vec<String> = most.iter().take(NAMED).map(|(n, b)| format!("{n} {}", mb(*b))).collect();
        out += &format!(" ({})", named.join(", "));
    }
    if let Some((total, free)) = r.memory.cma {
        out += &format!("; cma {} of {} free", mb(free), mb(total));
    }
    if let Some(h) = held {
        out += &format!(
            "; compositor counts {}: windows {}, images {}, text {}, effects {}, surfaces {}, display {}",
            mb(h.total),
            mb(h.windows),
            mb(h.images),
            mb(h.text),
            mb(h.effects),
            mb(h.surfaces),
            mb(h.display)
        );
        if h.aliases > 0 {
            out += &format!("; {} aliases claim {}", h.aliases, mb(h.aliases_claim));
        }
    }
    Some(out)
}

/// Whole megabytes (of 1024 KiB, as Activity Monitor shows them), to the nearest.
fn mb(bytes: u64) -> u64 {
    (bytes + (1 << 19)) >> 20
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reading::ProcFs;

    fn pi4() -> Reading {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/pi4").into();
        ProcFs { root, mounts: vec![], page_size: 4096, ticks_per_sec: 100.0 }.read(0.0, true).unwrap()
    }

    #[test]
    fn both_counts_on_a_line() {
        let held = CompositorGpuMemory {
            windows: 40 << 20,
            text: 3 << 20,
            display: 97 << 20,
            aliases: 12,
            aliases_claim: 237 << 20,
            ..Default::default()
        }
        .summed();
        let mut r = pi4();
        r.memory.cma = Some((512 << 20, 271 << 20));
        assert_eq!(
            line(&r, Some(&held)).unwrap(),
            "gpu memory 207 MB (compositor 207); cma 271 of 512 free; compositor counts 140: windows 40, \
             images 0, text 3, effects 0, surfaces 0, display 97; 12 aliases claim 237"
        );
        assert_eq!(line(&r, None).unwrap(), "gpu memory 207 MB (compositor 207); cma 271 of 512 free");
    }

    #[test]
    fn what_isnt_measured_is_said_and_with_nothing_there_is_no_line() {
        let mut r = pi4();
        r.memory.cma = None;
        r.processes.as_mut().unwrap().iter_mut().for_each(|p| p.drm.clear());
        assert_eq!(line(&r, None), None);
        let held = CompositorGpuMemory { images: 5 << 20, ..Default::default() }.summed();
        assert!(line(&r, Some(&held)).unwrap().starts_with("gpu memory not measured; compositor counts 5: "));
    }
}
