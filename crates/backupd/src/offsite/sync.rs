//! Sync between the vault's devices (`docs/sync-protocol.md`, #150), through the same
//! backup server and keys as offsite backup.
//!
//! One round ([`sync_once`]) sends what changed here, then takes in what the vault's
//! other devices sent:
//!
//! 1. **Send:** each synced document's new changes ([`Replica::outgoing`]), sealed
//!    for its log ([`backup_crypto::sync`]) and appended on the server; once all are
//!    up, they're marked sent ([`Replica::sent`]). A round cut short sends them
//!    again next time, which costs only bytes: an import ignores changes it has.
//! 2. **Receive:** the vault's records after the cursor, oldest first, opened and
//!    merged ([`Replica::import`]); the cursor moves past each one taken in, and
//!    the caller keeps it. This device's own records come back too, and change
//!    nothing.
//!
//! The store is behind [`Replica`] so the same round runs against a
//! [`db::Store`] (tests) and against dbd.

use backup_crypto::sync::{Payload, SyncKeys};
use db::Record;

use super::client::Client;
use super::{Error, Result};

/// Documents sent per request round trip with the store.
const BATCH: u32 = 200;
/// Records asked for per request.
const PAGE: u32 = 1000;
/// The change set origin of what other devices sent.
pub const ORIGIN: &str = "sync";

/// A store that syncs: [`db::Store`]'s sync methods.
pub trait Replica {
    /// What [`Replica::sent`] needs back to mark a batch sent.
    type Batch;
    fn outgoing(&mut self, limit: u32) -> Result<(Vec<Record>, Self::Batch)>;
    fn sent(&mut self, batch: Self::Batch) -> Result<()>;
    /// Merge `record`; whether anything changed. `Ok(None)` if this device doesn't
    /// sync the record's type, which it skips.
    fn import(&mut self, record: &Record, origin: &str) -> Result<Option<bool>>;
}

impl Replica for db::Store {
    type Batch = db::Outgoing;

    fn outgoing(&mut self, limit: u32) -> Result<(Vec<Record>, db::Outgoing)> {
        let out = self.sync_outgoing(limit).map_err(local)?;
        Ok((out.records.clone(), out))
    }

    fn sent(&mut self, batch: db::Outgoing) -> Result<()> {
        self.sync_sent(&batch).map_err(local)
    }

    fn import(&mut self, record: &Record, origin: &str) -> Result<Option<bool>> {
        if !self.sync_types().map_err(local)?.contains(&record.doc_type) {
            return Ok(None);
        }
        self.sync_import(record, origin).map(Some).map_err(local)
    }
}

fn local(e: db::Error) -> Error {
    Error::Local(e.to_string())
}

/// What one round did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Synced {
    /// Documents whose changes went up.
    pub sent: usize,
    /// Records taken in, and how many of them changed something here.
    pub received: usize,
    pub changed: usize,
    /// Records that didn't open or merge, skipped (see the log).
    pub skipped: usize,
    /// The last record taken in: the next round's cursor.
    pub cursor: u64,
}

/// One round: send what changed here, then take in what came since `cursor`.
pub fn sync_once<R: Replica>(
    client: &Client,
    keys: &SyncKeys,
    replica: &mut R,
    cursor: u64,
) -> Result<Synced> {
    let mut done = Synced { cursor, ..Synced::default() };
    loop {
        let (records, batch) = replica.outgoing(BATCH)?;
        if records.is_empty() {
            replica.sent(batch)?; // moves past what needed nothing sent
            break;
        }
        for record in &records {
            let (log, sealed) = keys.seal(&Payload {
                id: record.id.clone(),
                doc_type: record.doc_type.clone(),
                created: record.created,
                bytes: record.bytes.clone(),
            });
            client.sync_append(&log, &sealed)?;
        }
        done.sent += records.len();
        replica.sent(batch)?;
    }
    loop {
        let entries = client.sync_changes(done.cursor, PAGE)?;
        if entries.is_empty() {
            return Ok(done);
        }
        for entry in entries {
            match keys.open(&entry.log, &entry.record) {
                Ok(p) => {
                    let record =
                        Record { id: p.id, doc_type: p.doc_type, created: p.created, bytes: p.bytes };
                    match replica.import(&record, ORIGIN) {
                        Ok(Some(changed)) => {
                            done.received += 1;
                            done.changed += usize::from(changed);
                        }
                        Ok(None) => {}
                        // A record that won't merge is skipped rather than holding
                        // up every later one; its document catches up with the
                        // next change its device sends.
                        Err(e) => {
                            log::warn!("sync record {} for {}: {e}", entry.seq, record.id);
                            done.skipped += 1;
                        }
                    }
                }
                Err(e) => {
                    log::warn!("sync record {}: {e}", entry.seq);
                    done.skipped += 1;
                }
            }
            done.cursor = entry.seq;
        }
    }
}
