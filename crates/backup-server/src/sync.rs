//! Sync logs (`docs/sync-protocol.md`, #150): each vault's sealed sync records, in
//! the order they arrived.
//!
//! ```text
//! DATA/vaults/<vault>/sync/records   frames: log name (32 bytes) | length (4, BE) | record
//! DATA/vaults/<vault>/sync/index     where each record's frame starts: 8 bytes (BE) each
//! ```
//!
//! A record's sequence number is its place in the index, from 1. Devices append to
//! a document's log and read the vault's records after the last number they saw,
//! so one cursor covers every document. Nothing is ever overwritten or removed
//! (compaction comes later). Appends are serialized; an append cut short leaves
//! bytes after the last indexed frame, which the next append writes past, or a
//! partial index entry, which it cuts off.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub use backup_crypto::sync::{Entry, decode, encode};

/// The largest record accepted.
pub const MAX_RECORD: usize = 4 << 20;
/// The most bytes of records one read returns (one record over it still comes alone).
pub const MAX_READ: usize = 8 << 20;

pub struct SyncLogs {
    root: PathBuf,
    append: Mutex<()>,
}

impl SyncLogs {
    pub fn new(root: &Path) -> SyncLogs {
        SyncLogs { root: root.join("vaults"), append: Mutex::new(()) }
    }

    fn dir(&self, vault: &str) -> PathBuf {
        self.root.join(vault).join("sync")
    }

    /// Bytes of records `vault` holds.
    pub fn bytes(&self, vault: &str) -> io::Result<u64> {
        match fs::metadata(self.dir(vault).join("records")) {
            Ok(meta) => Ok(meta.len()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(0),
            Err(e) => Err(e),
        }
    }

    /// The last sequence number in `vault` (0 if none).
    pub fn last(&self, vault: &str) -> io::Result<u64> {
        match fs::metadata(self.dir(vault).join("index")) {
            Ok(meta) => Ok(meta.len() / 8),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(0),
            Err(e) => Err(e),
        }
    }

    /// Append `record` to log `log` (64 hex digits) in `vault`; its sequence number.
    pub fn append(&self, vault: &str, log: &str, record: &[u8]) -> io::Result<u64> {
        let name = hex::decode(log)
            .ok()
            .filter(|n| n.len() == 32)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a log name is 64 hex digits"))?;
        if record.is_empty() || record.len() > MAX_RECORD {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "record size"));
        }
        let _one_at_a_time = self.append.lock().unwrap_or_else(|e| e.into_inner());
        let dir = self.dir(vault);
        fs::create_dir_all(&dir)?;
        let mut index = OpenOptions::new().create(true).read(true).append(true).open(dir.join("index"))?;
        let indexed = index.metadata()?.len();
        if indexed % 8 != 0 {
            index.set_len(indexed - indexed % 8)?;
        }
        let mut records = OpenOptions::new().create(true).append(true).open(dir.join("records"))?;
        let at = records.metadata()?.len();
        let mut frame = Vec::with_capacity(36 + record.len());
        frame.extend_from_slice(&name);
        frame.extend_from_slice(&(record.len() as u32).to_be_bytes());
        frame.extend_from_slice(record);
        records.write_all(&frame)?;
        records.sync_data()?;
        index.write_all(&at.to_be_bytes())?;
        index.sync_data()?;
        Ok(indexed / 8 + 1)
    }

    /// `vault`'s records after sequence number `after`: up to `limit` of them, and
    /// about [`MAX_READ`] bytes.
    pub fn read(&self, vault: &str, after: u64, limit: usize) -> io::Result<Vec<Entry>> {
        let dir = self.dir(vault);
        let mut index = match File::open(dir.join("index")) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let count = index.metadata()?.len() / 8;
        if after >= count {
            return Ok(Vec::new());
        }
        let n = (count - after).min(limit as u64) as usize;
        let mut offsets = vec![0u8; n * 8];
        index.seek(SeekFrom::Start(after * 8))?;
        index.read_exact(&mut offsets)?;
        let mut records = File::open(dir.join("records"))?;
        let mut out = Vec::with_capacity(n);
        let mut bytes = 0;
        for (i, offset) in offsets.as_chunks::<8>().0.iter().enumerate() {
            records.seek(SeekFrom::Start(u64::from_be_bytes(*offset)))?;
            let mut head = [0u8; 36];
            records.read_exact(&mut head)?;
            let len = u32::from_be_bytes(head[32..].try_into().expect("4 bytes")) as usize;
            if !out.is_empty() && bytes + len > MAX_READ {
                break;
            }
            let mut record = vec![0u8; len];
            records.read_exact(&mut record)?;
            bytes += len;
            out.push(Entry { seq: after + 1 + i as u64, log: hex::encode(&head[..32]), record });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_come_back_in_order_after_a_cursor_and_survive_a_cut_short_append() {
        let dir = std::env::temp_dir().join(format!("sync-logs-{}", crate::registry::new_id()));
        let logs = SyncLogs::new(&dir);
        let (a, b) = ("aa".repeat(32), "bb".repeat(32));
        assert_eq!(logs.read("v", 0, 10).unwrap(), vec![]);
        assert_eq!(logs.append("v", &a, b"one").unwrap(), 1);
        assert_eq!(logs.append("v", &b, b"two").unwrap(), 2);
        assert_eq!(logs.append("v", &a, b"three").unwrap(), 3);
        let all = logs.read("v", 0, 10).unwrap();
        assert_eq!(
            all.iter().map(|e| (e.seq, e.record.as_slice())).collect::<Vec<_>>(),
            vec![(1, &b"one"[..]), (2, b"two"), (3, b"three")]
        );
        assert_eq!(all[1].log, b);
        assert_eq!(logs.read("v", 1, 1).unwrap()[0].record, b"two");
        assert_eq!(decode(&encode(&all)).unwrap(), all);

        // A crash mid-append: frame bytes with no index entry, and half an entry.
        let sync = dir.join("vaults/v/sync");
        OpenOptions::new().append(true).open(sync.join("records")).unwrap().write_all(b"junk").unwrap();
        OpenOptions::new().append(true).open(sync.join("index")).unwrap().write_all(&[0, 0, 0]).unwrap();
        assert_eq!(logs.append("v", &b, b"four").unwrap(), 4);
        assert_eq!(logs.read("v", 3, 10).unwrap()[0].record, b"four");
        assert_eq!(logs.last("v").unwrap(), 4);

        assert!(logs.append("v", "nothex", b"x").is_err());
        assert!(logs.append("v", &a, b"").is_err());
        assert!(logs.read("other", 0, 10).unwrap().is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }
}
