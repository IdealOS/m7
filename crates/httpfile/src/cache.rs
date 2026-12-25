//! What's been downloaded of a file, by the block, and who's reading it: where
//! the download is to go on ([`Cache::next`]) follows from those.
//!
//! Its readers are mostly in one place (a film's picture and its sound), and one
//! connection serves them all. A demuxer also looks at the index, often at the
//! file's end, before it reads from the top; blocks kept for a while save the
//! second reader asking for that again.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::{AHEAD, BEHIND, WAIT_TOLD};

/// The size of a block, and the most that's read at a time.
pub const CHUNK: u64 = 64 * 1024;
/// Bytes held at most, past what's around a reader.
const KEPT: u64 = AHEAD + BEHIND + 12 * 1024 * 1024;
/// A place this close ahead of where the connection is is read up to, rather than
/// asked for with a new request.
const SKIP: u64 = 1024 * 1024;
/// With readers waiting in two places, how much is read in one before going to the other.
const RUN_WAITED: u64 = 1024 * 1024;
/// How much is read ahead of one reader before it's another's turn, elsewhere.
const RUN_AHEAD: u64 = 8 * 1024 * 1024;

pub type ReaderId = u64;

struct Reader {
    /// Where it is, once it's read anything.
    at: Option<u64>,
    /// It's waiting for the bytes there.
    waiting: bool,
    /// The file is open for as long as one of these is.
    owner: bool,
}

struct Block {
    /// From the block's start: less than [`CHUNK`] if the rest isn't here yet.
    data: Vec<u8>,
    /// When it was last read or added to, by [`State::uses`].
    used: u64,
}

#[derive(Default)]
struct State {
    blocks: BTreeMap<u64, Block>,
    /// Bytes in `blocks`.
    held: u64,
    uses: u64,
    readers: HashMap<ReaderId, Reader>,
    last_id: ReaderId,
    /// Why the download stopped, if it did. The next read that needs more of it has it
    /// try again.
    error: Option<String>,
    /// No owner is left.
    closed: bool,
}

pub struct Cache {
    len: u64,
    state: Mutex<State>,
    changed: Condvar,
}

impl State {
    /// The first byte not here, from the start of the block `at` is in, looking no
    /// further than `end`.
    fn missing(&self, at: u64, end: u64) -> u64 {
        let first = at / CHUNK;
        let mut from = first * CHUNK;
        for (n, (&i, b)) in self.blocks.range(first..).enumerate() {
            if i != first + n as u64 || from >= end {
                break;
            }
            from += b.data.len() as u64;
            if (b.data.len() as u64) < CHUNK {
                break;
            }
        }
        from
    }

    /// Drop the blocks longest unused, but for those around a reader.
    fn shed(&mut self) {
        while self.held > KEPT {
            let near = |i: u64| {
                self.readers.values().filter_map(|r| r.at).any(|at| {
                    (i + 1) * CHUNK > at.saturating_sub(BEHIND) && i * CHUNK < at.saturating_add(AHEAD)
                })
            };
            let oldest = self.blocks.iter().filter(|(i, _)| !near(**i)).min_by_key(|(_, b)| b.used);
            let Some(i) = oldest.map(|(i, _)| *i) else { return };
            self.held -= self.blocks.remove(&i).map_or(0, |b| b.data.len() as u64);
        }
    }

    /// Copy what's here from `at` to `out`: how much that was.
    fn copy(&mut self, mut at: u64, out: &mut [u8]) -> usize {
        self.uses += 1;
        let mut done = 0;
        while done < out.len()
            && let Some(b) = self.blocks.get_mut(&(at / CHUNK))
            && let Some(here) = b.data.get((at % CHUNK) as usize..).filter(|h| !h.is_empty())
        {
            let n = here.len().min(out.len() - done);
            out[done..done + n].copy_from_slice(&here[..n]);
            b.used = self.uses;
            done += n;
            at += n as u64;
        }
        done
    }
}

impl Cache {
    pub fn new(len: u64) -> Cache {
        Cache { len, state: Mutex::default(), changed: Condvar::new() }
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("httpfile state")
    }

    /// A new reader. The file is closed once no `owner` is left.
    pub fn add(&self, owner: bool) -> ReaderId {
        let mut s = self.state();
        s.last_id += 1;
        let id = s.last_id;
        s.readers.insert(id, Reader { at: None, waiting: false, owner });
        id
    }

    pub fn remove(&self, reader: ReaderId) {
        let mut s = self.state();
        s.readers.remove(&reader);
        s.closed |= !s.readers.values().any(|r| r.owner);
        self.changed.notify_all();
    }

    /// How much is here past where `reader` is, as a part of the file: 1 if that's the
    /// rest, or as much as is ever read ahead.
    pub fn ahead(&self, reader: ReaderId) -> Option<f64> {
        let s = self.state();
        let at = s.readers.get(&reader)?.at.unwrap_or(0);
        let most = (at + AHEAD - CHUNK).min(self.len);
        let here = s.missing(at, most);
        Some(if here >= most { 1.0 } else { here.saturating_sub(at) as f64 / self.len as f64 })
    }

    /// Read from `at` for `reader`, waiting no longer than `stall` for it to come:
    /// `told` is called if that's more than a moment.
    pub fn read(
        &self,
        reader: ReaderId,
        at: u64,
        out: &mut [u8],
        stall: Duration,
        told: impl FnOnce(),
    ) -> io::Result<usize> {
        if out.is_empty() || at >= self.len {
            return Ok(0);
        }
        let (began, mut told) = (Instant::now(), Some(told));
        let mut s = self.state();
        let mut asked = false;
        let r = loop {
            if s.closed {
                break Err(io::Error::other("the file was closed"));
            }
            let n = s.copy(at, out);
            if n > 0 {
                break Ok(n);
            }
            // An error from before may have been while this was being read ahead: the
            // network can be back by now.
            if !std::mem::replace(&mut asked, true) {
                s.error = None;
                self.changed.notify_all();
            }
            if let Some(e) = &s.error {
                break Err(io::Error::other(e.clone()));
            }
            let waited = began.elapsed();
            if waited >= stall {
                break Err(io::Error::new(io::ErrorKind::TimedOut, "the server stopped sending"));
            }
            if waited >= WAIT_TOLD
                && let Some(told) = told.take()
            {
                told();
            }
            if let Some(r) = s.readers.get_mut(&reader)
                && !r.waiting
            {
                (r.at, r.waiting) = (Some(at), true);
                self.changed.notify_all();
            }
            let until = if told.is_some() { WAIT_TOLD.min(stall) } else { stall };
            s = self.changed.wait_timeout(s, until.saturating_sub(waited)).expect("httpfile state").0;
        };
        if let Some(reader) = s.readers.get_mut(&reader) {
            (reader.at, reader.waiting) = (Some(at + *r.as_ref().unwrap_or(&0) as u64), false);
        }
        // There may be room to read further ahead.
        self.changed.notify_all();
        r
    }

    /// Bytes downloaded, from `from`.
    pub fn add_bytes(&self, mut from: u64, mut bytes: &[u8]) {
        let mut s = self.state();
        s.uses += 1;
        let used = s.uses;
        while !bytes.is_empty() {
            let (i, within) = (from / CHUNK, (from % CHUNK) as usize);
            let n = bytes.len().min(CHUNK as usize - within);
            let block =
                s.blocks.entry(i).or_insert_with(|| Block { data: Vec::with_capacity(CHUNK as usize), used });
            block.used = used;
            // Some of it may be here already. A gap never is: a block is asked for from
            // what's here of it.
            let (had, after) = (block.data.len(), within + n);
            if within <= had && after > had {
                block.data.extend_from_slice(&bytes[had - within..n]);
                s.held += (after - had) as u64;
            }
            from += n as u64;
            bytes = &bytes[n..];
        }
        s.shed();
        self.changed.notify_all();
    }

    /// The download failed for good: tell whoever is waiting.
    pub fn fail(&self, error: String) {
        self.state().error = Some(error);
        self.changed.notify_all();
    }

    /// Wait until there's something to download: where from, or `None` once the file is
    /// closed. The connection is at byte `at` having read `run` of them, if there is one.
    pub fn next(&self, connection: Option<(u64, u64)>) -> Option<u64> {
        let mut s = self.state();
        loop {
            if s.closed {
                return None;
            }
            if s.error.is_none()
                && let Some(from) = self.wanted(&s, connection)
            {
                return Some(from);
            }
            s = self.changed.wait(s).expect("httpfile state");
        }
    }

    fn wanted(&self, s: &State, connection: Option<(u64, u64)>) -> Option<u64> {
        // Each reader's next missing byte, and how far ahead of it that is.
        let (mut waited, mut ahead) = (Vec::new(), Vec::new());
        for r in s.readers.values() {
            let Some(at) = r.at.filter(|at| *at < self.len) else { continue };
            let end = (at + AHEAD).min(self.len);
            let from = s.missing(at, end);
            if from < end {
                if r.waiting { &mut waited } else { &mut ahead }.push((from.saturating_sub(at), from));
            }
        }
        let (all, most) = if waited.is_empty() { (ahead, RUN_AHEAD) } else { (waited, RUN_WAITED) };
        let on_the_way = |from: u64| connection.is_some_and(|(at, _)| from >= at && from - at <= SKIP);
        let (here, elsewhere): (Vec<_>, Vec<_>) = all.into_iter().partition(|(_, from)| on_the_way(*from));
        let next = elsewhere.into_iter().min().map(|(_, from)| from);
        match connection {
            Some((at, run)) if !here.is_empty() && (run < most || next.is_none()) => Some(at),
            _ => next.or_else(|| here.into_iter().min().map(|(_, from)| from)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1024 * 1024;

    /// A cache of a `len` byte file with readers waiting at `waiting` and reading at `reading`.
    fn cache(len: u64, waiting: &[u64], reading: &[u64]) -> Cache {
        let c = Cache::new(len);
        for (places, wait) in [(waiting, true), (reading, false)] {
            for &at in places {
                let id = c.add(true);
                let mut s = c.state();
                let r = s.readers.get_mut(&id).unwrap();
                (r.at, r.waiting) = (Some(at), wait);
            }
        }
        c
    }

    fn fill(c: &Cache, from: u64, to: u64) {
        c.add_bytes(from, &vec![1; (to - from) as usize]);
    }

    #[test]
    fn it_goes_on_with_the_connection_and_asks_anew_only_elsewhere() {
        let c = cache(500 * MB, &[], &[0, MB]);
        fill(&c, 0, 3 * MB);
        assert_eq!(c.next(Some((3 * MB, 3 * MB))), Some(3 * MB), "ahead of both at once");
        assert_eq!(c.next(Some((3 * MB - 100, 9))), Some(3 * MB - 100), "a little way on is read up to");
        assert_eq!(c.next(Some((90 * MB, 9))), Some(3 * MB), "nobody's there");
        assert_eq!(c.next(None), Some(3 * MB));
    }

    #[test]
    fn who_waits_comes_before_reading_ahead_and_two_waiting_take_turns() {
        let c = cache(500 * MB, &[200 * MB], &[0]);
        fill(&c, 0, 3 * MB);
        assert_eq!(c.next(Some((3 * MB, 10))), Some(200 * MB));
        let c = cache(500 * MB, &[200 * MB, 400 * MB], &[]);
        assert_eq!(c.next(Some((200 * MB, RUN_WAITED - 1))), Some(200 * MB));
        assert_eq!(c.next(Some((200 * MB, RUN_WAITED))), Some(400 * MB));
    }

    #[test]
    fn readers_apart_are_each_read_ahead_of_in_long_runs() {
        let c = cache(500 * MB, &[], &[0, 300 * MB]);
        fill(&c, 0, 2 * MB);
        assert_eq!(c.next(Some((2 * MB, 2 * MB))), Some(2 * MB), "though the other has nothing");
        assert_eq!(c.next(Some((2 * MB, RUN_AHEAD))), Some(300 * MB));
    }

    #[test]
    fn it_keeps_whats_around_its_readers_and_a_bounded_lot_besides() {
        let c = cache(500 * MB, &[], &[100 * MB]);
        fill(&c, 490 * MB, 491 * MB);
        for i in 0..90 {
            fill(&c, i * MB, (i + 1) * MB);
        }
        assert!(c.state().held <= KEPT + MB);
        assert!(c.state().missing(490 * MB, 500 * MB) == 490 * MB, "long unused");
        fill(&c, 96 * MB, 148 * MB);
        for i in 200..260 {
            fill(&c, i * MB, (i + 1) * MB);
        }
        assert_eq!(c.state().missing(96 * MB, 148 * MB), 148 * MB, "all around the reader");
        assert!(c.state().held <= KEPT);
    }

    #[test]
    fn as_much_as_is_ever_read_ahead_counts_as_all_of_it() {
        let c = cache(500 * MB, &[], &[MB]);
        fill(&c, 0, 6 * MB);
        assert_eq!(c.ahead(1), Some(0.01));
        fill(&c, 6 * MB, MB + AHEAD);
        assert_eq!(c.ahead(1), Some(1.0));
        let s = c.state();
        assert_eq!(c.wanted(&s, None), None, "and no more is asked for");
    }

    #[test]
    fn a_failure_while_reading_ahead_isnt_the_next_reads() {
        let c = std::sync::Arc::new(cache(500 * MB, &[], &[0]));
        fill(&c, 0, CHUNK);
        c.fail("the network went".into());
        let read = |at| c.read(1, at, &mut [0; 10], Duration::from_secs(5), || {});
        assert_eq!(read(0).unwrap(), 10, "that's here");
        let d = c.clone();
        let back = std::thread::spawn(move || {
            let from = d.next(None).unwrap();
            fill(&d, from, from + CHUNK);
        });
        assert_eq!(read(CHUNK).unwrap(), 10);
        back.join().unwrap();
        let d = c.clone();
        let gone = std::thread::spawn(move || {
            d.next(None).unwrap();
            // Once it's waited for.
            while !d.state().readers[&1].waiting {
                std::thread::sleep(Duration::from_millis(1));
            }
            d.fail("the network went".into());
        });
        assert!(read(9 * CHUNK).unwrap_err().to_string().contains("went"));
        gone.join().unwrap();
    }

    #[test]
    fn a_block_part_here_is_gone_on_with() {
        let c = cache(500 * MB, &[CHUNK + 900], &[]);
        fill(&c, CHUNK, CHUNK + 500);
        assert_eq!(c.next(None), Some(CHUNK + 500));
        fill(&c, CHUNK + 200, CHUNK + 1000);
        let mut out = [0; 200];
        assert_eq!(c.state().copy(CHUNK + 900, &mut out), 100);
        assert_eq!(c.state().held, 1000);
    }
}
