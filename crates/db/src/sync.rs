//! Sync between devices (#149; the protocol is `docs/sync-protocol.md`).
//!
//! The store's half of sync, with no network: what to send, and taking in what
//! other devices sent. A service (syncd) carries [`Record`]s between devices,
//! sealed, through the sync server.
//!
//! - **Which documents:** those of the synced types, a list this device keeps
//!   ([`Store::set_sync_types`]). Every other type stays on the device.
//! - **Outgoing:** [`Store::sync_outgoing`] gives each synced document changed
//!   since the last call, with its Loro updates since the version last handed
//!   over, and [`Store::sync_sent`] records that they're on their way. What a
//!   device imported is counted as sent, so it never goes back.
//! - **Incoming:** [`Store::sync_import`] merges a record into its document (or
//!   makes it) as one change set by `origin`, rewriting the JSON copy, links and
//!   search like any write, so live queries see it. Undo works on it as on any
//!   change set: it writes a new change, which syncs in turn.
//! - **Deletes** must reach devices that were away, so a synced document's delete
//!   is also written into its Loro state: `sys.deleted`, beside the `data` map the
//!   JSON copy is read from. A delete and an edit made apart both stay: the
//!   document stays deleted with the edit in its history, and undoing the delete
//!   on any device brings it back for all. A document deleted before its type
//!   was synced has no mark, and doesn't sync.
//! - **Erasing** everywhere ([`crate::erase()`]) writes `sys.erased` too. A device that
//!   takes it in lets go of the document's files, as the one that erased it did; only
//!   its Loro state stays, to tell devices that were away. Nothing brings an erased
//!   document back, whatever else was done to it meanwhile. (A device from before this
//!   sees a plain delete, and keeps the files.)
//! - **Text fields** (see [`schemas::text_fields`]) are text from when a document is
//!   made, and [`Store::set_sync_types`] converts those from before. A plain string
//!   other devices have already becomes text when it's edited, in a way that gives
//!   devices that do so apart the same text (see `loro_json`).
//! - **Blobs** don't sync yet: a document that refers to one arrives without it
//!   (see [`crate::refs`]).
//! - **Links** to documents that haven't arrived yet are fine: `links` already
//!   keeps a target's id whether or not it exists.

use std::collections::HashSet;

use loro::{ExportMode, LoroDoc, LoroValue, VersionVector};
use protocol::db::valid_type;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::Value;

use crate::{
    Before, Kind, Result, Store, body_refs, change_set, checked_json, delete_row, invalid, load, log_change,
    log_state, loro_json, now_ms, pages, record_version, refs, restore_row, retention, schemas, write_tx,
    write_views,
};

/// What other devices erased that this one still has files of.
#[derive(Debug, Default)]
pub(crate) struct ErasedElsewhere {
    pub ids: HashSet<String>,
    pub blobs: HashSet<String>,
}

/// The Loro root map for the store's own fields, apart from `data`.
pub const SYS: &str = "sys";

/// One document's changes, as they travel between devices.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub id: String,
    pub doc_type: String,
    /// When it was made (ms), which a device that hasn't seen it needs.
    pub created: i64,
    /// When it was last changed (ms), on the device sending it. None from a device
    /// that doesn't say: the change then counts as made when it arrives.
    pub updated: Option<i64>,
    /// Loro updates (or, for a document trimmed past the version last sent, a
    /// snapshot): anything `LoroDoc::import` takes.
    pub bytes: Vec<u8>,
}

/// What [`Store::sync_outgoing`] found: records to send, and how far it looked.
#[derive(Debug, Clone, Default)]
pub struct Outgoing {
    pub records: Vec<Record>,
    /// Each record's document's version, encoded, which [`Store::sync_sent`] keeps.
    versions: Vec<Vec<u8>>,
    /// The `doc_versions.seq` this looked from.
    from: i64,
    /// The last `doc_versions.seq` looked at.
    through: i64,
}

impl Outgoing {
    /// Each record's document's version, encoded, in order: what
    /// [`Store::sync_mark_sent`] takes back.
    pub fn versions(&self) -> &[Vec<u8>] {
        &self.versions
    }

    /// The `doc_versions.seq` this looked from.
    pub fn from(&self) -> i64 {
        self.from
    }

    /// The last `doc_versions.seq` looked at.
    pub fn through(&self) -> i64 {
        self.through
    }
}

impl Store {
    /// The types this device syncs.
    pub fn sync_types(&self) -> Result<Vec<String>> {
        read_types(&self.conn)
    }

    /// Sync these types, and only these. A type added is looked through from the
    /// start, so documents it already has go out; what was sent stays sent. Chat can't be
    /// synced ([`protocol::chat::TYPES`]).
    pub fn set_sync_types(&mut self, types: &[&str]) -> Result<()> {
        if let Some(bad) = types.iter().find(|t| !valid_type(t)) {
            return invalid(format!("not a document type: {bad:?}"));
        }
        if let Some(chat) = types.iter().find(|t| protocol::chat::TYPES.contains(t)) {
            return invalid(format!("{chat} documents stay on this device"));
        }
        let mut new: Vec<String> = types.iter().map(|t| t.to_string()).collect();
        new.sort();
        new.dedup();
        let tx = write_tx(&mut self.conn)?;
        let old = read_types(&tx)?;
        let added: Vec<&String> = new.iter().filter(|t| !old.contains(t)).collect();
        if !added.is_empty() {
            // Before every change, and a new number each time: a round under way sees that
            // it was moved (`sync_mark_sent`), even one that began at the start itself.
            tx.execute("UPDATE meta SET value = min(value, 0) - 1 WHERE key = 'sync_seq'", [])?;
        }
        for t in added {
            make_text(&tx, t, self.peer)?;
        }
        let json = serde_json::to_string(&new).map_err(|e| crate::Error::Invalid(e.to_string()))?;
        tx.execute("UPDATE meta SET value = ?1 WHERE key = 'sync_types'", [json])?;
        tx.commit()?;
        Ok(())
    }

    /// Up to `limit` synced documents changed since the last [`Store::sync_sent`],
    /// oldest change first, each with what's new since it was last sent. Nothing
    /// changes until `sync_sent`, so a failed upload is simply asked for again.
    pub fn sync_outgoing(&self, limit: u32) -> Result<Outgoing> {
        self.sync_outgoing_within(limit, u64::MAX)
    }

    /// [`Store::sync_outgoing`], stopping once about `max_bytes` of records are
    /// in (one bigger record still comes alone), to fit a bus message.
    pub fn sync_outgoing_within(&self, limit: u32, max_bytes: u64) -> Result<Outgoing> {
        let tx = self.conn.unchecked_transaction()?;
        let cursor: i64 = tx.query_row("SELECT value FROM meta WHERE key = 'sync_seq'", [], |r| r.get(0))?;
        let types = serde_json::to_string(&read_types(&tx)?).unwrap_or_else(|_| "[]".into());
        let mut stmt = tx.prepare(
            "SELECT d.doc, d.id, d.type, d.created, d.updated, d.deleted IS NOT NULL, max(v.seq) AS s
             FROM doc_versions v JOIN documents d ON d.doc = v.doc
             WHERE v.seq > ?1 AND d.type IN (SELECT value FROM json_each(?2))
             GROUP BY d.doc ORDER BY s LIMIT ?3",
        )?;
        let rows = stmt
            .query_map(params![cursor, types, limit], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, bool>(5)?,
                    r.get::<_, i64>(6)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out = Outgoing { from: cursor, through: cursor, ..Outgoing::default() };
        let mut total = 0u64;
        for (row, id, doc_type, created, updated, deleted, seq) in rows {
            if total >= max_bytes {
                break;
            }
            out.through = seq;
            let doc = load(&tx, row, self.peer)?;
            // Deleted before its type was synced: other devices never had it.
            if deleted && !is_deleted(&doc) {
                continue;
            }
            let sent = sent_version(&tx, row)?;
            let now = doc.oplog_vv();
            // A document made empty has no changes, but still has to go once.
            if sent.includes_vv(&now) && (!now.is_empty() || was_sent(&tx, row)?) {
                continue;
            }
            // A document trimmed past what was sent (see `reclaim`) can only send
            // all it has.
            let bytes =
                doc.export(ExportMode::updates(&sent)).or_else(|_| doc.export(ExportMode::Snapshot))?;
            total += bytes.len() as u64;
            out.records.push(Record { id, doc_type, created, updated: Some(updated), bytes });
            out.versions.push(now.encode());
        }
        Ok(out)
    }

    /// Record that `out`'s records are on their way, so they aren't sent again.
    pub fn sync_sent(&mut self, out: &Outgoing) -> Result<()> {
        let sent: Vec<(&str, &[u8])> =
            out.records.iter().map(|r| r.id.as_str()).zip(out.versions.iter().map(Vec::as_slice)).collect();
        self.sync_mark_sent(&sent, Some(out.from), out.through)
    }

    /// [`Store::sync_sent`] from its parts, as they cross the bus: each sent
    /// document's id and version ([`Outgoing::versions`]), [`Outgoing::from`] (none
    /// from a backupd that doesn't say) and [`Outgoing::through`].
    pub fn sync_mark_sent(&mut self, sent: &[(&str, &[u8])], from: Option<i64>, through: i64) -> Result<()> {
        let tx = write_tx(&mut self.conn)?;
        for (id, version) in sent {
            let Some(row) = row_of(&tx, id)? else { continue };
            let mut done = sent_version(&tx, row)?;
            done.merge(&VersionVector::decode(version)?);
            save_sent(&tx, row, &done)?;
        }
        // If it isn't where the records were looked for from, a type was added while they
        // were on their way ([`Store::set_sync_types`]): keep looking from the start.
        tx.execute(
            "UPDATE meta SET value = max(value, ?1) WHERE key = 'sync_seq' AND value = coalesce(?2, value)",
            params![through, from],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Merge a record from another device into its document, or make the
    /// document, as one change set by `origin` (the device it came from). Returns
    /// whether anything changed: a record already here changes nothing.
    pub fn sync_import(&mut self, record: &Record, origin: &str) -> Result<bool> {
        if !valid_type(&record.doc_type) {
            return invalid(format!("not a document type: {:?}", record.doc_type));
        }
        if uuid::Uuid::parse_str(&record.id).is_err() {
            return invalid(format!("not a document id: {:?}", record.id));
        }
        let meta = LoroDoc::decode_import_blob_meta(&record.bytes, true)?;
        let peer = self.peer;
        let tx = write_tx(&mut self.conn)?;
        if !synced(&tx, &record.doc_type)? {
            return invalid(format!("{} documents don't sync on this device", record.doc_type));
        }
        let found: Option<(i64, String, i64, bool)> = tx
            .query_row(
                "SELECT doc, type, updated, deleted IS NOT NULL FROM documents WHERE id = ?1",
                [&record.id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let now = now_ms();
        // When the change was made, not when it got here. Another device's clock may
        // be ahead, but nothing here was changed in the future.
        let made = record.updated.map_or(now, |at| at.min(now));
        // Pictures and files stay on the device they're on: refer to them anyway.
        let expect = |doc: &LoroDoc| match is_erased(doc) {
            true => Ok(()),
            false => refs::expect(&tx, &Value::Object(loro_json::read(doc))),
        };
        let mut erased = None;
        let mut pages = Vec::new();
        let (row, changed) = match found {
            Some((_, doc_type, ..)) if doc_type != record.doc_type => {
                return invalid(format!("document {} is a {doc_type}, not a {}", record.id, record.doc_type));
            }
            Some((row, doc_type, updated, was_deleted)) => {
                let doc = load(&tx, row, peer)?;
                let before = Before::of(&doc);
                import(&doc, record)?;
                if doc.oplog_vv() == before.vv {
                    (row, false)
                } else {
                    expect(&doc)?;
                    let set = change_set(&tx, now, origin, None)?;
                    // The later of the two sides' changes. It always moves on: a
                    // document that says the same time as before is taken for unchanged.
                    let at = made.max(updated + 1);
                    match (was_deleted, is_deleted(&doc)) {
                        (false, false) => {
                            // More than one last change: edits made apart.
                            if doc.oplog_frontiers().len() > 1 {
                                body_refs::follow(&tx, &record.id, &doc_type, &doc)?;
                            }
                            log_change(&tx, row, &doc_type, &doc, &before, set, at)?
                        }
                        (false, true) => {
                            log_state(&tx, row, &doc, &before.vv, set)?;
                            delete_row(&tx, row, set, now, &doc.oplog_frontiers())?;
                        }
                        (true, false) => {
                            log_state(&tx, row, &doc, &before.vv, set)?;
                            restore_row(&tx, row, &doc_type, &doc, set, at)?;
                        }
                        // Edited while deleted: kept in its history, still deleted.
                        (true, true) => {
                            log_state(&tx, row, &doc, &before.vv, set)?;
                            record_version(
                                &tx,
                                row,
                                set,
                                Kind::Update,
                                &before.frontiers,
                                &doc.oplog_frontiers(),
                            )?;
                        }
                    }
                    if is_erased(&doc) {
                        erased = Some(let_go(&tx, row)?);
                        pages = pages::erase(&tx, &record.id)?;
                    }
                    (row, true)
                }
            }
            None => {
                let doc = LoroDoc::new();
                import(&doc, record)?;
                doc.set_peer_id(peer)?;
                expect(&doc)?;
                let deleted = is_deleted(&doc);
                tx.execute(
                    "INSERT INTO documents (id, type, created, updated, creator, deleted)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![record.id, record.doc_type, record.created, made, origin, deleted.then_some(now)],
                )?;
                let row = tx.last_insert_rowid();
                tx.execute(
                    "INSERT INTO doc_state (doc, snapshot) VALUES (?1, ?2)",
                    params![row, doc.export(ExportMode::Snapshot)?],
                )?;
                let set = change_set(&tx, now, origin, None)?;
                record_version(
                    &tx,
                    row,
                    set,
                    Kind::Create,
                    &loro::Frontiers::default(),
                    &doc.oplog_frontiers(),
                )?;
                if !deleted {
                    write_views(&tx, row, &record.doc_type, &checked_json(&doc)?, false)?;
                    retention::record_blobs(&tx, row, set)?;
                }
                (row, true)
            }
        };
        // Whatever arrived is on the server already: don't send it back.
        let mut sent = sent_version(&tx, row)?;
        sent.merge(&meta.partial_end_vv);
        save_sent(&tx, row, &sent)?;
        tx.commit()?;
        // If this process ends before it's seen to, the daily compaction deletes the files.
        if let Some(blobs) = erased {
            self.erased.ids.insert(record.id.clone());
            self.erased.ids.extend(pages);
            self.erased.blobs.extend(blobs);
        }
        Ok(changed)
    }
}

/// Make the text fields of `doc_type`'s documents that no other device has yet
/// collaborative text, if they're still plain strings. It isn't an edit: the
/// documents read the same, and keep when they were last changed.
fn make_text(tx: &Transaction, doc_type: &str, peer: u64) -> Result<()> {
    let texts = schemas::text_fields(doc_type);
    if texts.is_empty() {
        return Ok(());
    }
    let rows: Vec<i64> = tx
        .prepare(
            "SELECT doc FROM documents WHERE type = ?1 AND doc NOT IN (SELECT doc FROM sync_sent) ORDER BY doc",
        )?
        .query_map([doc_type], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut set = None;
    for row in rows {
        let doc = load(tx, row, peer)?;
        let before = doc.oplog_vv();
        loro_json::make_text(&doc, texts)?;
        doc.commit();
        if doc.oplog_vv() != before {
            let set = match set {
                Some(s) => s,
                None => *set.insert(change_set(tx, now_ms(), "sync", None)?),
            };
            log_state(tx, row, &doc, &before, set)?;
        }
    }
    Ok(())
}

/// Mark document `row` deleted (or not) in its Loro state, as part of change set
/// `set`, if its type syncs: the delete then travels with its changes.
pub(crate) fn mark_deleted(
    tx: &Transaction,
    row: i64,
    doc_type: &str,
    doc: &LoroDoc,
    deleted: bool,
    set: i64,
) -> Result<()> {
    if !deleted && is_erased(doc) {
        return invalid("it was deleted permanently from every device");
    }
    if !synced(tx, doc_type)? || is_deleted(doc) == deleted {
        return Ok(());
    }
    let before = doc.oplog_vv();
    doc.get_map(SYS).insert("deleted", deleted)?;
    doc.commit();
    log_state(tx, row, doc, &before, set)
}

/// Mark document `row`, of a type that syncs, erased in its Loro state as part of change
/// set `set`, and deleted, which is all a device from before erasing everywhere knows.
pub(crate) fn mark_erased(tx: &Transaction, row: i64, doc: &LoroDoc, set: i64) -> Result<()> {
    let before = doc.oplog_vv();
    let sys = doc.get_map(SYS);
    sys.insert("deleted", true)?;
    sys.insert("erased", true)?;
    doc.commit();
    log_state(tx, row, doc, &before, set)
}

/// Forget every blob document `row`, erased, uses or used, in any version. Returns them.
pub(crate) fn let_go(tx: &Transaction, row: i64) -> Result<Vec<String>> {
    let blobs = tx
        .prepare_cached(
            "SELECT hash FROM version_blobs WHERE doc = ?1 UNION SELECT hash FROM blob_refs WHERE doc = ?1
             UNION SELECT hash FROM absent_refs WHERE doc = ?1",
        )?
        .query_map([row], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    tx.prepare_cached("DELETE FROM version_blobs WHERE doc = ?1")?.execute([row])?;
    refs::clear(tx, row)?;
    Ok(blobs)
}

/// Whether `doc` is marked deleted (see [`mark_deleted`]), or erased, which is for good:
/// undoing its delete on a device that hadn't heard doesn't bring it back.
pub(crate) fn is_deleted(doc: &LoroDoc) -> bool {
    marked(doc, "deleted") || is_erased(doc)
}

/// Whether `doc` is marked erased (see [`mark_erased`]).
pub(crate) fn is_erased(doc: &LoroDoc) -> bool {
    marked(doc, "erased")
}

fn marked(doc: &LoroDoc, key: &str) -> bool {
    matches!(doc.get_map(SYS).get(key), Some(loro::ValueOrContainer::Value(LoroValue::Bool(true))))
}

fn import(doc: &LoroDoc, record: &Record) -> Result<()> {
    let status = doc.import(&record.bytes)?;
    if status.pending.is_some() {
        // Loro would hold them in memory only, and they'd be lost.
        return invalid(format!("the record for {} needs earlier changes that aren't here yet", record.id));
    }
    Ok(())
}

pub(crate) fn read_types(conn: &Connection) -> Result<Vec<String>> {
    let json: String = conn.query_row("SELECT value FROM meta WHERE key = 'sync_types'", [], |r| r.get(0))?;
    serde_json::from_str(&json).map_err(|e| crate::Error::Invalid(format!("sync_types: {e}")))
}

pub(crate) fn synced(conn: &Connection, doc_type: &str) -> Result<bool> {
    Ok(read_types(conn)?.iter().any(|t| t == doc_type))
}

fn row_of(conn: &Connection, id: &str) -> Result<Option<i64>> {
    Ok(conn.query_row("SELECT doc FROM documents WHERE id = ?1", [id], |r| r.get(0)).optional()?)
}

fn sent_version(conn: &Connection, row: i64) -> Result<VersionVector> {
    let bytes: Option<Vec<u8>> =
        conn.query_row("SELECT version FROM sync_sent WHERE doc = ?1", [row], |r| r.get(0)).optional()?;
    Ok(match bytes {
        Some(b) => VersionVector::decode(&b)?,
        None => VersionVector::default(),
    })
}

fn was_sent(conn: &Connection, row: i64) -> Result<bool> {
    Ok(conn.query_row("SELECT EXISTS (SELECT 1 FROM sync_sent WHERE doc = ?1)", [row], |r| r.get(0))?)
}

fn save_sent(tx: &Transaction, row: i64, sent: &VersionVector) -> Result<()> {
    tx.execute(
        "INSERT INTO sync_sent (doc, version) VALUES (?1, ?2) ON CONFLICT (doc) DO UPDATE SET version = excluded.version",
        params![row, sent.encode()],
    )?;
    Ok(())
}
