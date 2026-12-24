//! `osctl bus bench`: round-trip latency, request throughput and pub/sub
//! throughput through the running broker.
//!
//! It opens a second connection as its own echo service, so it measures the whole
//! path (client, socket, broker, socket, service and back) with nothing else
//! installed. The last line is `BENCH key=value ...` for scripts.

use std::fmt;
use std::time::{Duration, Instant};

use bus_client::Client;
use serde_json::json;

/// Requests kept in flight for the throughput test, unless they're too big.
const IN_FLIGHT: usize = 64;
const LATENCY_SAMPLES: usize = 2000;
const WARMUP: usize = 200;
/// The latency test stops early after this long, with at least `MIN_SAMPLES`: a
/// 1 MB round trip takes tens of milliseconds on a Pi.
const MAX_LATENCY_TEST: Duration = Duration::from_secs(10);
const MIN_SAMPLES: usize = 100;
/// Publishes sent before waiting for the subscriber to catch up, unless they're too big.
const PUBLISH_BATCH: usize = 1000;
/// Most bytes of payload on their way to one connection at a time: half of what the
/// broker queues for one before it closes it for falling behind
/// (`busd::server::OUTBOX_BYTES`).
const MAX_UNREAD_BYTES: usize = 8 * 1024 * 1024;

/// `most` messages of `size` bytes, or as many as [`MAX_UNREAD_BYTES`] holds. 1,000
/// publishes of 64 KB are 64 MB, which the broker closed the subscriber for.
fn at_once(most: usize, size: usize) -> usize {
    (MAX_UNREAD_BYTES / size.max(1)).clamp(1, most)
}

pub struct Report {
    pub size: usize,
    pub p50: Duration,
    pub p99: Duration,
    pub requests_per_s: f64,
    pub publishes_per_s: f64,
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let us = |d: Duration| d.as_secs_f64() * 1e6;
        writeln!(f, "bus benchmark, {}-byte payloads", self.size)?;
        writeln!(f, "  round trip p50     {:>9.1} µs", us(self.p50))?;
        writeln!(f, "  round trip p99     {:>9.1} µs", us(self.p99))?;
        writeln!(
            f,
            "  requests/s         {:>9.0}  ({} in flight)",
            self.requests_per_s,
            at_once(IN_FLIGHT, self.size)
        )?;
        writeln!(
            f,
            "  publishes/s        {:>9.0}  (one subscriber, {} at a time)",
            self.publishes_per_s,
            at_once(PUBLISH_BATCH, self.size)
        )?;
        writeln!(
            f,
            "BENCH size={} rtt_p50_us={:.1} rtt_p99_us={:.1} requests_per_s={:.0} publishes_per_s={:.0}",
            self.size,
            us(self.p50),
            us(self.p99),
            self.requests_per_s,
            self.publishes_per_s
        )
    }
}

/// `service` is a second connection to the same broker as `bus`.
pub async fn run(bus: &Client, service: Client, duration: Duration, size: usize) -> Result<Report, String> {
    let e = |e: bus_client::CallError| e.to_string();
    let conn = bus.hello().await.map_err(e)?.conn;
    let name = format!("bench-{}-{conn}", std::process::id());
    service.claim(&name).await.map_err(e)?;
    let echo = tokio::spawn({
        let service = service.clone();
        async move { crate::commands::echo(&service).await }
    });
    let payload = json!("x".repeat(size));

    // Latency: one request at a time.
    let mut samples = Vec::with_capacity(LATENCY_SAMPLES);
    let began = Instant::now();
    for i in 0..WARMUP + LATENCY_SAMPLES {
        if samples.len() >= MIN_SAMPLES && began.elapsed() > MAX_LATENCY_TEST {
            break;
        }
        let started = Instant::now();
        bus.request(&name, "echo", payload.clone()).await.map_err(e)?;
        if i >= WARMUP {
            samples.push(started.elapsed());
        }
    }
    samples.sort_unstable();
    let p50 = samples[samples.len() / 2];
    let p99 = samples[samples.len() * 99 / 100];

    // Throughput: keep that many requests going for `duration`.
    let deadline = Instant::now() + duration;
    let started = Instant::now();
    let mut workers = Vec::new();
    for _ in 0..at_once(IN_FLIGHT, size) {
        let (bus, name, payload) = (bus.clone(), name.clone(), payload.clone());
        workers.push(tokio::spawn(async move {
            let mut done = 0u64;
            while Instant::now() < deadline {
                bus.request(&name, "echo", payload.clone()).await?;
                done += 1;
            }
            Ok::<u64, bus_client::CallError>(done)
        }));
    }
    let mut done = 0;
    for w in workers {
        done += w.await.map_err(|e| e.to_string())?.map_err(e)?;
    }
    let requests_per_s = done as f64 / started.elapsed().as_secs_f64();

    // Pub/sub: publish in batches and wait for each to arrive. An unpaced flood
    // would only measure how fast the broker drops the subscriber for falling
    // behind (its queue is bounded on purpose).
    let topic = format!("{name}.pub");
    let mut sub = service.subscribe(&topic).await.map_err(e)?;
    let batch = at_once(PUBLISH_BATCH, size);
    let batches = ((requests_per_s * duration.as_secs_f64()) as usize / batch).clamp(1, 200);
    let started = Instant::now();
    for _ in 0..batches {
        for _ in 0..batch {
            bus.publish(&topic, payload.clone()).await.map_err(e)?;
        }
        for _ in 0..batch {
            sub.next().await.ok_or("the bus closed the subscriber's connection")?;
        }
    }
    let publishes_per_s = (batches * batch) as f64 / started.elapsed().as_secs_f64();

    echo.abort();
    Ok(Report { size, p50, p99, requests_per_s, publishes_per_s })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unread_messages_fit_the_brokers_queue() {
        assert_eq!((at_once(PUBLISH_BATCH, 64), at_once(IN_FLIGHT, 32 * 1024)), (1000, 64));
        assert_eq!((at_once(PUBLISH_BATCH, 65536), at_once(IN_FLIGHT, 1 << 20)), (128, 8));
        assert_eq!((at_once(IN_FLIGHT, 0), at_once(IN_FLIGHT, usize::MAX)), (64, 1));
        const { assert!(MAX_UNREAD_BYTES * 2 <= busd::server::OUTBOX_BYTES) };
    }
}
