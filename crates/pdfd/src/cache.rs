//! Pages already drawn, so a page scrolled away and back (or shown again at a
//! size it had) needn't be drawn again. It holds at most so many bytes, for every
//! document together, and forgets the page used longest ago first.

use std::sync::Arc;

use crate::surface::Frame;

/// A page of a file at a size. Its file is named by its hash, so whoever opens the
/// same file again is shown the same pages; only what dbd let them read has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub file: String,
    pub page: u32,
    pub width: u32,
    pub height: u32,
}

pub struct Cache {
    limit: usize,
    bytes: usize,
    /// Oldest use first.
    entries: Vec<(Key, Arc<Frame>)>,
}

impl Cache {
    /// A cache holding at most `limit` bytes of pages.
    pub fn new(limit: usize) -> Cache {
        Cache { limit, bytes: 0, entries: Vec::new() }
    }

    /// The page at `key`, if it's here; it's now the most recently used.
    pub fn get(&mut self, key: &Key) -> Option<Arc<Frame>> {
        let i = self.entries.iter().position(|(k, _)| k == key)?;
        let entry = self.entries.remove(i);
        let frame = entry.1.clone();
        self.entries.push(entry);
        Some(frame)
    }

    /// Keep `frame` as `key`, forgetting the pages used longest ago to make room.
    /// One bigger than the whole cache isn't kept.
    pub fn put(&mut self, key: Key, frame: Arc<Frame>) {
        self.remove(|k| *k == key);
        if frame.bytes() > self.limit {
            return;
        }
        while self.bytes + frame.bytes() > self.limit {
            let (_, old) = self.entries.remove(0);
            self.bytes -= old.bytes();
        }
        self.bytes += frame.bytes();
        self.entries.push((key, frame));
    }

    /// Whether the page at `key` is here, without counting that as a use.
    pub fn has(&self, key: &Key) -> bool {
        self.entries.iter().any(|(k, _)| k == key)
    }

    /// Forget every page of `file`.
    pub fn forget(&mut self, file: &str) {
        self.remove(|k| k.file == file);
    }

    fn remove(&mut self, matches: impl Fn(&Key) -> bool) {
        let bytes = &mut self.bytes;
        self.entries.retain(|(k, f)| {
            let gone = matches(k);
            if gone {
                *bytes -= f.bytes();
            }
            !gone
        });
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(file: &str, page: u32) -> Key {
        Key { file: file.into(), page, width: 1, height: 1 }
    }

    fn frame(bytes: usize) -> Arc<Frame> {
        Arc::new(Frame { width: 1, height: 1, rgba: vec![0; bytes] })
    }

    #[test]
    fn the_page_used_longest_ago_goes_first() {
        let mut c = Cache::new(10);
        c.put(key("a", 1), frame(4));
        c.put(key("a", 2), frame(4));
        assert!(c.has(&key("a", 2)), "looking isn't using");
        assert!(c.get(&key("a", 1)).is_some(), "1 is now the newest");
        c.put(key("a", 3), frame(4));
        assert!(c.get(&key("a", 2)).is_none(), "2 made room");
        assert!(c.get(&key("a", 1)).is_some() && c.get(&key("a", 3)).is_some());
        assert_eq!(c.bytes(), 8);
        // Kept again under the same key: replaced, not counted twice.
        c.put(key("a", 3), frame(2));
        assert_eq!(c.bytes(), 6);
        // Bigger than the cache: not kept, and nothing else is pushed out.
        c.put(key("b", 1), frame(11));
        assert_eq!(c.bytes(), 6);
        assert!(c.get(&key("b", 1)).is_none());
        c.put(key("b", 1), frame(1));
        c.forget("a");
        assert_eq!(c.bytes(), 1);
        assert!(c.get(&key("b", 1)).is_some());
    }
}
