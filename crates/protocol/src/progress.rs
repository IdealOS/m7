//! Progress: how far something an app asked for has got, the same way
//! everywhere (a picture from the web, files from a share, a sync).
//!
//! A service method that can take a while may be asked as a streamed request
//! (see [`crate::Message::Stream`]). Asked that way, it sends [`Part`]s,
//! `{"progress": {"done": 65536, "total": 1234567, "unit": "bytes"}}`, as it
//! goes, then answers as it would have without them. Asked as a plain request
//! it just answers. Parts are throttled with a [`Reporter`]: never more often
//! than [`Reporter::EVERY`], and for bytes not for less than
//! [`Reporter::BYTES_STEP`] more. The SDK's `requestWithProgress` and
//! `loadWithProgress` ask this way, and its `progressBar` shows a [`Progress`].
//!
//! Progress is for now, not for keeping: it goes on streams, not into
//! documents.

use std::io::{self, Read};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// What [`Progress`] counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "ProgressUnit"))]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    /// Bytes: a download, a file copied.
    #[default]
    Bytes,
    /// Things: files imported, messages synced.
    Items,
}

/// How far something has got: `done` of `total` (if known) `unit`s.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Progress {
    /// How much is done.
    pub done: u64,
    /// Of how much, if known. Without it, show that something is happening,
    /// not how far it has got.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    /// What `done` and `total` count; bytes if left out.
    #[serde(default)]
    pub unit: Unit,
    /// What it's doing now, when that's worth showing: "Connecting", or the
    /// name of the file being copied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    /// For work made of items that each take a while (files imported, each
    /// copied in bytes): how far the item under way has got.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<Box<Progress>>,
}

impl Progress {
    /// `done` of `total` bytes.
    pub fn bytes(done: u64, total: Option<u64>) -> Self {
        Progress { done, total, ..Default::default() }
    }

    /// `done` of `total` items.
    pub fn items(done: u64, total: Option<u64>) -> Self {
        Progress { done, total, unit: Unit::Items, ..Default::default() }
    }

    /// The same, saying what it's doing now.
    pub fn with_step(mut self, step: impl Into<String>) -> Self {
        self.step = Some(step.into());
        self
    }

    /// The same, with how far the item under way has got.
    pub fn with_item(mut self, item: Progress) -> Self {
        self.item = Some(Box::new(item));
        self
    }

    /// How far along, 0 to 1, if the total is known.
    pub fn fraction(&self) -> Option<f64> {
        match self.total {
            Some(0) => Some(1.0),
            Some(t) => Some((self.done as f64 / t as f64).min(1.0)),
            None => None,
        }
    }

    /// Whether all of a known total is done.
    pub fn is_complete(&self) -> bool {
        self.total.is_some_and(|t| self.done >= t)
    }
}

/// A part of a streamed answer that tells how the work is going.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "ProgressPart"))]
pub struct Part {
    pub progress: Progress,
}

impl From<Progress> for Part {
    fn from(progress: Progress) -> Self {
        Part { progress }
    }
}

/// Passes [`Progress`] on to `on`, not too often: the first, the last
/// ([`Reporter::finish`]) and a complete one always; the rest only once
/// [`Reporter::EVERY`] has passed since the last one told and `done` has
/// grown by the step ([`Reporter::BYTES_STEP`] for bytes, 1 for items).
pub struct Reporter<F: FnMut(Progress)> {
    on: F,
    every: Duration,
    step: Option<u64>,
    /// `done` and when, of the last one told.
    told: Option<(u64, Instant)>,
    /// The last one heard, if it wasn't told.
    held: Option<Progress>,
}

impl<F: FnMut(Progress)> Reporter<F> {
    /// The least time between two parts.
    pub const EVERY: Duration = Duration::from_millis(100);
    /// The least growth in bytes between two parts.
    pub const BYTES_STEP: u64 = 64 * 1024;

    pub fn new(on: F) -> Self {
        Reporter { on, every: Self::EVERY, step: None, told: None, held: None }
    }

    /// Tell at most this often instead of [`Reporter::EVERY`] (zero: whenever
    /// `done` has grown by the step).
    pub fn every(mut self, every: Duration) -> Self {
        self.every = every;
        self
    }

    /// Tell only once `done` has grown by `step`, whatever the unit.
    pub fn step(mut self, step: u64) -> Self {
        self.step = Some(step);
        self
    }

    /// Hear how it's going now; `on` is told if it's time.
    pub fn tell(&mut self, p: Progress) {
        let due = match self.told {
            None => true,
            Some(_) if p.is_complete() => true,
            Some((done, at)) => {
                let step = self.step.unwrap_or(match p.unit {
                    Unit::Bytes => Self::BYTES_STEP,
                    Unit::Items => 1,
                });
                p.done.saturating_sub(done) >= step && at.elapsed() >= self.every
            }
        };
        if due {
            self.told = Some((p.done, Instant::now()));
            self.held = None;
            (self.on)(p);
        } else {
            self.held = Some(p);
        }
    }

    /// The work ended at `p`: tell it, unless the last one told was as far.
    pub fn end(&mut self, p: Progress) {
        self.held = None;
        if self.told.is_none_or(|(done, _)| done != p.done) {
            self.told = Some((p.done, Instant::now()));
            (self.on)(p);
        }
    }

    /// Tell the last one heard, if it hasn't been: call it when the work ends.
    pub fn finish(&mut self) {
        if let Some(p) = self.held.take() {
            self.told = Some((p.done, Instant::now()));
            (self.on)(p);
        }
    }
}

/// A reader that tells a [`Reporter`] how many bytes have been read through
/// it, of `total` if known. Call [`Reporter::finish`] when done reading.
pub struct CountingReader<'a, R, F: FnMut(Progress)> {
    inner: R,
    done: u64,
    total: Option<u64>,
    reporter: &'a mut Reporter<F>,
}

impl<'a, R, F: FnMut(Progress)> CountingReader<'a, R, F> {
    pub fn new(inner: R, total: Option<u64>, reporter: &'a mut Reporter<F>) -> Self {
        CountingReader { inner, done: 0, total, reporter }
    }

    /// Bytes read so far.
    pub fn done(&self) -> u64 {
        self.done
    }

    /// What it reads from.
    pub fn get_ref(&self) -> &R {
        &self.inner
    }
}

impl<R: Read, F: FnMut(Progress)> Read for CountingReader<'_, R, F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n > 0 {
            self.done += n as u64;
            self.reporter.tell(Progress::bytes(self.done, self.total));
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bytes_read_as_fetch_always_wrote_them() {
        let p: Progress = serde_json::from_value(json!({"done": 10, "total": 20})).unwrap();
        assert_eq!(p, Progress::bytes(10, Some(20)));
        let p: Progress = serde_json::from_value(json!({"done": 3})).unwrap();
        assert_eq!(p, Progress::bytes(3, None));
    }

    #[test]
    fn a_part_is_progress_under_its_name() {
        let part = Part::from(
            Progress::items(2, Some(5)).with_step("IMG_2041.HEIC").with_item(Progress::bytes(100, Some(400))),
        );
        assert_eq!(
            serde_json::to_value(&part).unwrap(),
            json!({"progress": {"done": 2, "total": 5, "unit": "items", "step": "IMG_2041.HEIC",
                "item": {"done": 100, "total": 400, "unit": "bytes"}}})
        );
        assert_eq!(serde_json::from_value::<Part>(serde_json::to_value(&part).unwrap()).unwrap(), part);
    }

    #[test]
    fn fraction_and_complete() {
        assert_eq!(Progress::bytes(5, Some(20)).fraction(), Some(0.25));
        assert_eq!(Progress::bytes(30, Some(20)).fraction(), Some(1.0));
        assert_eq!(Progress::bytes(0, Some(0)).fraction(), Some(1.0));
        assert_eq!(Progress::bytes(5, None).fraction(), None);
        assert!(Progress::items(3, Some(3)).is_complete());
        assert!(!Progress::items(3, None).is_complete());
    }

    fn heard(every: Duration, step: Option<u64>, ps: &[Progress]) -> Vec<u64> {
        let mut out = Vec::new();
        let mut r = Reporter::new(|p: Progress| out.push(p.done)).every(every);
        if let Some(s) = step {
            r = r.step(s);
        }
        for p in ps {
            r.tell(p.clone());
        }
        r.finish();
        drop(r);
        out
    }

    #[test]
    fn bytes_are_told_a_step_apart_and_the_last_always() {
        let ps: Vec<Progress> = (1..=10).map(|k| Progress::bytes(k * 20_000, None)).collect();
        // 64 KiB apart: 20k first, then 100k, 180k; 200k at the finish.
        assert_eq!(heard(Duration::ZERO, None, &ps), [20_000, 100_000, 180_000, 200_000]);
    }

    #[test]
    fn items_are_told_each_one_unless_too_soon() {
        let ps: Vec<Progress> = (1..=4).map(|k| Progress::items(k, Some(10))).collect();
        assert_eq!(heard(Duration::ZERO, None, &ps), [1, 2, 3, 4]);
        // An hour apart: just the first and the last.
        assert_eq!(heard(Duration::from_secs(3600), None, &ps), [1, 4]);
    }

    #[test]
    fn a_complete_one_is_told_at_once() {
        let ps = [Progress::items(1, Some(3)), Progress::items(2, Some(3)), Progress::items(3, Some(3))];
        let mut out = Vec::new();
        let mut r = Reporter::new(|p: Progress| out.push(p.done)).every(Duration::from_secs(3600));
        for p in ps {
            r.tell(p);
        }
        drop(r);
        assert_eq!(out, [1, 3]);
    }

    #[test]
    fn the_end_is_told_once() {
        let mut out = Vec::new();
        let mut r = Reporter::new(|p: Progress| out.push(p.done));
        r.end(Progress::bytes(0, Some(0)));
        r.tell(Progress::bytes(5, None));
        r.end(Progress::bytes(5, None));
        drop(r);
        assert_eq!(out, [0, 5]);
    }

    #[test]
    fn a_counting_reader_counts() {
        let data = vec![7u8; 200_000];
        let mut out = Vec::new();
        let mut r = Reporter::new(|p: Progress| out.push(p)).every(Duration::ZERO);
        let mut read = Vec::new();
        let mut c = CountingReader::new(&data[..], Some(data.len() as u64), &mut r);
        c.read_to_end(&mut read).unwrap();
        assert_eq!(c.done(), 200_000);
        r.finish();
        drop(r);
        assert_eq!(read, data);
        assert!(out.len() >= 2, "told as it read, not just at the end");
        assert_eq!(out.last(), Some(&Progress::bytes(200_000, Some(200_000))));
    }
}
