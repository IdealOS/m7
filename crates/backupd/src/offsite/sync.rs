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
use bus_client::Client as Bus;
use db::Record;
use protocol::db::{self as wire, SYNC_BATCH_BYTES, SyncImported, SyncOutgoing, SyncRecord, SyncSkipped};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::client::Client;
use super::files::{self, Shared, Told};
use super::removing;
use super::{Error, Result};

/// Documents sent per request round trip with the store.
const BATCH: u32 = 200;
/// Records asked for per request.
const PAGE: u32 = 1000;
/// The change set origin of what other devices sent.
pub const ORIGIN: &str = "sync";

/// A store that syncs: [`db::Store`]'s sync methods, or dbd's.
pub trait Replica {
    /// What [`Replica::sent`] needs back to mark a batch sent.
    type Batch;
    /// Up to `limit` documents' new changes, and about [`SYNC_BATCH_BYTES`] of them.
    fn outgoing(&mut self, limit: u32) -> Result<(Vec<Record>, Self::Batch)>;
    fn sent(&mut self, batch: Self::Batch) -> Result<()>;
    /// Merge records from other devices, leaving alone those of types this device
    /// doesn't sync.
    fn import(&mut self, records: Vec<Record>, origin: &str) -> Result<SyncImported>;
}

impl Replica for db::Store {
    type Batch = db::Outgoing;

    fn outgoing(&mut self, limit: u32) -> Result<(Vec<Record>, db::Outgoing)> {
        let out = self.sync_outgoing_within(limit, SYNC_BATCH_BYTES).map_err(local)?;
        Ok((out.records.clone(), out))
    }

    fn sent(&mut self, batch: db::Outgoing) -> Result<()> {
        self.sync_sent(&batch).map_err(local)
    }

    fn import(&mut self, records: Vec<Record>, origin: &str) -> Result<SyncImported> {
        let types = self.sync_types().map_err(local)?;
        let mut done = SyncImported::default();
        for record in records {
            if !types.contains(&record.doc_type) {
                done.ignored += 1;
                continue;
            }
            match self.sync_import(&record, origin) {
                Ok(true) => done.changed += 1,
                Ok(false) => done.unchanged += 1,
                Err(e) => done.skipped.push(SyncSkipped { id: record.id, why: e.to_string() }),
            }
        }
        Ok(done)
    }
}

fn local(e: db::Error) -> Error {
    Error::Local(e.to_string())
}

/// dbd, over the bus, from a blocking thread: what backupd syncs.
pub struct DbReplica {
    bus: Bus,
    runtime: tokio::runtime::Handle,
}

/// How long a round waits for dbd to answer one call: an import of a full batch
/// on the Pi takes seconds, not minutes.
pub const DB_CALL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

impl DbReplica {
    /// Call from a blocking thread (`spawn_blocking`) of `runtime`.
    pub fn new(bus: Bus, runtime: tokio::runtime::Handle) -> DbReplica {
        DbReplica { bus, runtime }
    }

    fn call<T: DeserializeOwned>(&self, method: &str, params: Value) -> Result<T> {
        // A call that never answers would hold the round (and sync's lock) forever.
        let answer = self
            .runtime
            .block_on(tokio::time::timeout(DB_CALL_TIMEOUT, self.bus.request(wire::SERVICE, method, params)))
            .map_err(|_| Error::Local(format!("db {method}: no answer in {} s", DB_CALL_TIMEOUT.as_secs())))?
            .map_err(|e| Error::Local(format!("db {method}: {e}")))?;
        serde_json::from_value(answer).map_err(|e| Error::Local(format!("db {method} answered oddly: {e}")))
    }
}

impl Replica for DbReplica {
    type Batch = SyncOutgoing;

    fn outgoing(&mut self, limit: u32) -> Result<(Vec<Record>, SyncOutgoing)> {
        let out: SyncOutgoing =
            self.call(wire::method::SYNC_OUTGOING, json!({"limit": limit, "max_bytes": SYNC_BATCH_BYTES}))?;
        let records = out
            .records
            .iter()
            .map(|r| {
                let bytes = hex::decode(&r.bytes)
                    .map_err(|_| Error::Local(format!("db sent bad bytes for {}", r.id)))?;
                Ok(Record {
                    id: r.id.clone(),
                    doc_type: r.doc_type.clone(),
                    created: r.created,
                    updated: r.updated,
                    bytes,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok((records, out))
    }

    fn sent(&mut self, out: SyncOutgoing) -> Result<()> {
        let ids: Vec<&str> = out.records.iter().map(|r| r.id.as_str()).collect();
        let params = json!({"ids": ids, "versions": out.versions, "from": out.from, "through": out.through});
        self.call::<Value>(wire::method::SYNC_SENT, params).map(|_| ())
    }

    fn import(&mut self, records: Vec<Record>, origin: &str) -> Result<SyncImported> {
        let records: Vec<SyncRecord> = records
            .into_iter()
            .map(|r| SyncRecord {
                id: r.id,
                doc_type: r.doc_type,
                created: r.created,
                updated: r.updated,
                bytes: hex::encode(r.bytes),
            })
            .collect();
        self.call(wire::method::SYNC_IMPORT, json!({"records": records, "origin": origin}))
    }
}

/// What one round did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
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
    /// What was told of the files of synced documents, for the caller to keep
    /// ([`super::state::State::take_in`]) before the cursor.
    pub told: Vec<Told>,
}

impl Synced {
    /// The files it was told the place of.
    pub fn files(&self) -> Vec<&Shared> {
        let files = self.told.iter().filter_map(|t| match t {
            Told::Files(files) => Some(files),
            Told::Erased(_) => None,
        });
        files.flatten().collect()
    }
}

/// The types of the vault's records that aren't documents but tell of files. They count
/// as types for [`cursor_for`]: a build from before one passed its records over.
pub const FILE_TYPES: [&str; 2] = [files::TYPE, removing::TYPE];

/// Where to read the vault's records from: `cursor`, which was reached syncing
/// the types `then`, unless a type in `now` wasn't one of them. Its records were
/// passed over, so everything is read again; what's here already changes nothing.
pub fn cursor_for(cursor: u64, then: &[String], now: &[String]) -> u64 {
    if now.iter().all(|t| then.contains(t)) { cursor } else { 0 }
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
                updated: record.updated,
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
        let (mut batch, mut bytes) = (Vec::new(), 0u64);
        for entry in entries {
            match keys.open(&entry.log, &entry.record) {
                Ok(p) if FILE_TYPES.contains(&p.doc_type.as_str()) => {
                    let told = if p.doc_type == files::TYPE {
                        files::read(&p.bytes).map(Told::Files)
                    } else {
                        removing::read(&p.bytes).map(Told::Erased)
                    };
                    match told {
                        Ok(told) => done.told.push(told),
                        Err(e) => {
                            log::warn!("sync record {}: {e}", entry.seq);
                            done.skipped += 1;
                        }
                    }
                }
                Ok(p) => {
                    bytes += p.bytes.len() as u64;
                    batch.push(Record {
                        id: p.id,
                        doc_type: p.doc_type,
                        created: p.created,
                        updated: p.updated,
                        bytes: p.bytes,
                    });
                }
                // Not this vault's key, or damaged: skipped rather than holding up
                // every later record.
                Err(e) => {
                    log::warn!("sync record {}: {e}", entry.seq);
                    done.skipped += 1;
                }
            }
            if bytes >= SYNC_BATCH_BYTES {
                take_in(replica, std::mem::take(&mut batch), &mut done)?;
                bytes = 0;
            }
            // Past records still in `batch`: if taking it in fails, so does the
            // round, and the caller keeps its old cursor (taking in again is harmless).
            done.cursor = entry.seq;
        }
        take_in(replica, batch, &mut done)?;
    }
}

/// Merge a batch, counting what it did. A record that won't merge is skipped;
/// its document catches up with the next change its device sends.
fn take_in<R: Replica>(replica: &mut R, batch: Vec<Record>, done: &mut Synced) -> Result<()> {
    if batch.is_empty() {
        return Ok(());
    }
    let got = replica.import(batch, ORIGIN)?;
    done.received += (got.changed + got.unchanged) as usize;
    done.changed += got.changed as usize;
    done.skipped += got.skipped.len();
    for s in got.skipped {
        log::warn!("sync: {} didn't merge: {}", s.id, s.why);
    }
    Ok(())
}
