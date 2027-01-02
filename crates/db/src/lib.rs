//! The document store behind the `db` service.
//!
//! Each document is a Loro document, the source of truth. SQLite (WAL mode) holds,
//! all written in one transaction per change:
//!
//! - the Loro snapshot (`doc_state`) and a log of incremental updates since it
//!   (`changes`), folded back into the snapshot every [`COMPACT_AFTER`] updates;
//! - a JSON copy of the data (`doc_json`), which queries run against;
//! - a contentless FTS5 row of every string in the document, for search, and one
//!   of its title, for type-ahead search (`find`).
//!
//! Every write belongs to a change set, which records when it happened and who made
//! it (`origin`); history and undo build on these.
//!
//! Spike C measured this write path at about 0.1 ms per write on a Mac.

pub mod access;
pub mod blobs;
pub mod bodies;
mod body_refs;
mod cache;
pub mod checkpoint;
mod erase;
pub mod export;
mod file;
pub mod find;
mod history;
pub mod import;
pub mod live;
mod put_away;
pub use put_away::put_away;
mod loro_json;
mod pages;
pub mod points;
mod purge;
pub mod query;
mod reclaim;
mod refs;
mod rename_apps;
pub mod retention;
pub mod schemas;
pub mod spent;
pub mod sql;
/// SHA-256, which names blobs (in the protocol crate, which osctl uses too).
pub use protocol::sha256;
pub mod sync;
mod text;
mod timeline;

pub use blobs::{BlobInfo, Blobs};
pub use cache::CacheUsage;
pub use erase::{Erase, Erased, Forgotten, Leaving, erase, finish as finish_erasing, let_go};
pub use file::file_in;
pub use history::FieldChange;
pub use history::{ChangeSet, Version};
pub use live::Watches;
pub use loro_json::merge_texts;
pub use points::{PointInfo, Points, WentBack};
pub use purge::Purged;
pub use reclaim::{MAX_TRIM_BATCH, Trimmed, Vacuumed};
pub use refs::{Backlink, Link, valid_hash as valid_blob_hash};
pub use rename_apps::RenamedApps;
pub use retention::{Compacted, Retention, THIN_ROWS, Thinned, compact_history, finish_compaction};
pub use sync::{Outgoing, Record};

use std::collections::HashMap;
use std::path::Path;

use loro::{ExportMode, Frontiers, LoroDoc};
use protocol::db::{Doc, Query, valid_type};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params};
use serde_json::{Map, Value};

/// Updates logged per document before they're folded into its snapshot.
pub const COMPACT_AFTER: i64 = 64;

/// Most bytes of a document's JSON copy. Bulk data belongs in blobs.
pub const MAX_DOC_BYTES: usize = 1024 * 1024;

const SCHEMA: &str = "
CREATE TABLE meta (key TEXT PRIMARY KEY, value ANY) STRICT;
CREATE TABLE documents (
    doc     INTEGER PRIMARY KEY,
    id      TEXT NOT NULL UNIQUE,   -- UUIDv7
    type    TEXT NOT NULL,
    created INTEGER NOT NULL,       -- ms since the epoch
    updated INTEGER NOT NULL,
    deleted INTEGER                 -- set when deleted; the state stays for history
) STRICT;
CREATE TABLE doc_state (
    doc      INTEGER PRIMARY KEY REFERENCES documents (doc),
    snapshot BLOB NOT NULL,
    updates  INTEGER NOT NULL DEFAULT 0  -- rows in changes since the snapshot
) STRICT;
-- Only live documents have a JSON copy, so queries never see deleted ones.
CREATE TABLE doc_json (
    doc  INTEGER PRIMARY KEY REFERENCES documents (doc),
    type TEXT NOT NULL,
    json TEXT NOT NULL
) STRICT;
CREATE INDEX doc_json_type ON doc_json (type, doc);
CREATE TABLE change_sets (
    id     INTEGER PRIMARY KEY,
    at     INTEGER NOT NULL,
    origin TEXT NOT NULL            -- who made it: a service name or app id
) STRICT;
-- Loro updates not yet folded into their document's snapshot.
CREATE TABLE changes (
    seq        INTEGER PRIMARY KEY,
    doc        INTEGER NOT NULL REFERENCES documents (doc),
    change_set INTEGER NOT NULL REFERENCES change_sets (id),
    bytes      BLOB NOT NULL
) STRICT;
CREATE INDEX changes_doc ON changes (doc, seq);
CREATE VIRTUAL TABLE fts USING fts5 (text, content='', contentless_delete=1);
";

/// Changes to the schema, in order: entry `i` takes a database from version
/// `i + 1` to `i + 2`. A new database gets [`SCHEMA`] (version 1) and then all of them.
const MIGRATIONS: &[&str] = &[
    // 2: history and undo. Each change set's effect on each document, as Loro
    // versions before and after, kept forever (unlike `changes`, which compaction
    // empties). `undoes` marks a change set made by undoing another.
    "CREATE TABLE doc_versions (
        doc        INTEGER NOT NULL REFERENCES documents (doc),
        change_set INTEGER NOT NULL REFERENCES change_sets (id),
        kind       TEXT NOT NULL,   -- create, update, delete or restore
        before     BLOB NOT NULL,   -- Loro frontiers, encoded
        after      BLOB NOT NULL,
        PRIMARY KEY (doc, change_set)
    ) STRICT;
    CREATE INDEX doc_versions_set ON doc_versions (change_set);
    ALTER TABLE change_sets ADD COLUMN undoes INTEGER REFERENCES change_sets (id);",
    // 3: links and blobs. Both are kept like doc_json: rows for live documents only,
    // rewritten with each change from the `{"$link": id}` and `{"$blob": hash}`
    // values in the document (see `refs`).
    "CREATE TABLE links (
        src  INTEGER NOT NULL REFERENCES documents (doc),
        path TEXT NOT NULL,         -- the field holding the link, such as `from`
        dst  TEXT NOT NULL,         -- the target's id; it may not exist (yet, or any more)
        PRIMARY KEY (src, path)
    ) STRICT;
    CREATE INDEX links_dst ON links (dst, src);
    CREATE TABLE blobs (
        hash    TEXT PRIMARY KEY,   -- SHA-256, lowercase hex; the file is blobs/ab/cdef...
        size    INTEGER NOT NULL,
        created INTEGER NOT NULL
    ) STRICT;
    CREATE TABLE blob_refs (
        doc  INTEGER NOT NULL REFERENCES documents (doc),
        path TEXT NOT NULL,
        hash TEXT NOT NULL REFERENCES blobs (hash),
        PRIMARY KEY (doc, path)
    ) STRICT;
    CREATE INDEX blob_refs_hash ON blob_refs (hash);",
    // 4: who created each document (the origin of its create), so an app can be
    // given the documents it made (`$createdBy`).
    "ALTER TABLE documents ADD COLUMN creator TEXT;
    UPDATE documents SET creator = (
        SELECT cs.origin FROM doc_versions v JOIN change_sets cs ON cs.id = v.change_set
        WHERE v.doc = documents.doc AND v.kind = 'create');
    CREATE INDEX documents_creator ON documents (creator, doc);",
    // 5: history compaction (see `retention`). Pinned versions are never thinned
    // out, and each version records the blobs its data refers to, so a blob is
    // deleted only once no kept version needs it. Thinning a version drops its rows.
    "ALTER TABLE doc_versions ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;
    CREATE TABLE version_blobs (
        doc        INTEGER NOT NULL,
        change_set INTEGER NOT NULL,
        hash       TEXT NOT NULL REFERENCES blobs (hash),
        PRIMARY KEY (doc, change_set, hash),
        FOREIGN KEY (doc, change_set) REFERENCES doc_versions (doc, change_set) ON DELETE CASCADE
    ) STRICT;
    CREATE INDEX version_blobs_hash ON version_blobs (hash);",
    // 6: the order versions were written in, which live queries follow. Change set
    // ids can't say it: an import's documents join its first change set, after
    // newer ones may have been made. `version_seq` counts every version written;
    // versions from before this have 0.
    "ALTER TABLE doc_versions ADD COLUMN seq INTEGER NOT NULL DEFAULT 0;
    CREATE INDEX doc_versions_seq ON doc_versions (seq);
    INSERT INTO meta (key, value) VALUES ('version_seq', 0);",
    // 7: indexes on the columns that refer to change sets, so deleting a change
    // set (history compaction drops the ones with no versions left) looks up
    // what still refers to it rather than reading every row of `changes` and
    // `change_sets` for each. After trimming 18,000 documents the Pi's compaction
    // deleted tens of thousands of change sets that way, and dbd answered
    // nothing for many minutes.
    "CREATE INDEX changes_set ON changes (change_set);
    CREATE INDEX change_sets_undoes ON change_sets (undoes);",
    // 8: cached blobs (see `cache`): copies of things fetched from elsewhere,
    // kept until `expires` for the documents in `cache_refs`, which name them
    // by hash as plain strings, so history never keeps them.
    "CREATE TABLE cache (
        hash    TEXT PRIMARY KEY REFERENCES blobs (hash),
        expires INTEGER NOT NULL
    ) STRICT;
    CREATE INDEX cache_expires ON cache (expires);
    CREATE TABLE cache_refs (
        hash TEXT NOT NULL REFERENCES cache (hash),
        doc  TEXT NOT NULL,         -- the id of the document it's for
        PRIMARY KEY (hash, doc)
    ) STRICT;",
    // 9: sync between devices (see `sync`). For each document of a synced type,
    // the Loro version this device last handed to sync, so the next upload is only
    // what came after. `sync_seq` is how far through `doc_versions` sync has
    // looked (negative: from the start, versions from before migration 6 included), and
    // `sync_types` the synced types, a JSON array.
    "CREATE TABLE sync_sent (
        doc     INTEGER PRIMARY KEY REFERENCES documents (doc),
        version BLOB NOT NULL       -- a Loro version vector, encoded
    ) STRICT;
    INSERT INTO meta (key, value) VALUES ('sync_seq', -1), ('sync_types', '[]');",
    // 10: each live document's title, for type-ahead search (see `find`), with
    // prefix indexes so a one- or two-letter prefix is quick. Documents there
    // already are given theirs after opening, a batch at a time.
    find::SCHEMA,
    // 11: a row of the few fields questions ask about for each live email (see
    // `sql`'s `emails` view), kept in step with doc_json by triggers. Counting
    // unread mail read every email's JSON before, many seconds on the Pi; this
    // reads a few MB.
    "CREATE TABLE email_rows (
        doc            INTEGER PRIMARY KEY REFERENCES documents (doc),
        sender_name    TEXT,
        sender_address TEXT,
        subject        TEXT,
        date           INTEGER,    -- ms since the epoch
        is_read        INTEGER NOT NULL,
        is_starred     INTEGER NOT NULL,
        category       TEXT
    ) STRICT;
    CREATE INDEX email_rows_date ON email_rows (date);
    CREATE INDEX email_rows_read ON email_rows (is_read, date);
    CREATE INDEX email_rows_category ON email_rows (category COLLATE NOCASE, date);
    CREATE INDEX email_rows_sender ON email_rows (sender_address COLLATE NOCASE);
    CREATE TRIGGER email_rows_insert AFTER INSERT ON doc_json WHEN NEW.type = 'Email' BEGIN
        DELETE FROM email_rows WHERE doc = NEW.doc;
        INSERT INTO email_rows VALUES (NEW.doc, NEW.json ->> '$.from.name',
        NEW.json ->> '$.from.address',
        NEW.json ->> '$.subject',
        NEW.json ->> '$.date',
        CASE WHEN NEW.json ->> '$.read' = 0 THEN 0 ELSE 1 END,
        EXISTS (SELECT 1 FROM json_each(NEW.json, '$.labels') WHERE value = 'STARRED'),
        CASE
            WHEN EXISTS (SELECT 1 FROM json_each(NEW.json, '$.labels') WHERE value = 'SENT') THEN 'sent'
            ELSE coalesce(NEW.json ->> '$.category', (
                SELECT lower(substr(value, 10)) FROM json_each(NEW.json, '$.labels')
                WHERE value IN ('CATEGORY_PERSONAL', 'CATEGORY_SOCIAL', 'CATEGORY_PROMOTIONS',
                                'CATEGORY_UPDATES', 'CATEGORY_FORUMS')))
        END);
    END;
    CREATE TRIGGER email_rows_update AFTER UPDATE OF json ON doc_json WHEN NEW.type = 'Email' BEGIN
        DELETE FROM email_rows WHERE doc = NEW.doc;
        INSERT INTO email_rows VALUES (NEW.doc, NEW.json ->> '$.from.name',
        NEW.json ->> '$.from.address',
        NEW.json ->> '$.subject',
        NEW.json ->> '$.date',
        CASE WHEN NEW.json ->> '$.read' = 0 THEN 0 ELSE 1 END,
        EXISTS (SELECT 1 FROM json_each(NEW.json, '$.labels') WHERE value = 'STARRED'),
        CASE
            WHEN EXISTS (SELECT 1 FROM json_each(NEW.json, '$.labels') WHERE value = 'SENT') THEN 'sent'
            ELSE coalesce(NEW.json ->> '$.category', (
                SELECT lower(substr(value, 10)) FROM json_each(NEW.json, '$.labels')
                WHERE value IN ('CATEGORY_PERSONAL', 'CATEGORY_SOCIAL', 'CATEGORY_PROMOTIONS',
                                'CATEGORY_UPDATES', 'CATEGORY_FORUMS')))
        END);
    END;
    CREATE TRIGGER email_rows_delete AFTER DELETE ON doc_json WHEN OLD.type = 'Email' BEGIN
        DELETE FROM email_rows WHERE doc = OLD.doc;
    END;
    INSERT INTO email_rows SELECT doc, json ->> '$.from.name',
        json ->> '$.from.address',
        json ->> '$.subject',
        json ->> '$.date',
        CASE WHEN json ->> '$.read' = 0 THEN 0 ELSE 1 END,
        EXISTS (SELECT 1 FROM json_each(json, '$.labels') WHERE value = 'STARRED'),
        CASE
            WHEN EXISTS (SELECT 1 FROM json_each(json, '$.labels') WHERE value = 'SENT') THEN 'sent'
            ELSE coalesce(json ->> '$.category', (
                SELECT lower(substr(value, 10)) FROM json_each(json, '$.labels')
                WHERE value IN ('CATEGORY_PERSONAL', 'CATEGORY_SOCIAL', 'CATEGORY_PROMOTIONS',
                                'CATEGORY_UPDATES', 'CATEGORY_FORUMS')))
        END FROM doc_json WHERE type = 'Email';",
];

const SCHEMA_VERSION: i64 = 1 + MIGRATIONS.len() as i64;

#[derive(Debug)]
pub enum Error {
    /// No live document has this id.
    NotFound(String),
    /// The request makes no sense: a bad type name, filter or document.
    Invalid(String),
    Sqlite(rusqlite::Error),
    /// Loro couldn't apply, load or export a document's state.
    Loro(String),
    /// A file outside the database (a snapshot or blob) couldn't be read or written.
    Io(String),
    /// A snapshot would use more of the disk than it may: nothing of it was kept.
    NoRoom(String),
    /// The caller may not do this (see [`access`]).
    Denied(String),
    /// The answer comes to more than this many bytes. Reading stopped there.
    TooBig {
        most: usize,
    },
    /// Another connection held the write lock for the whole busy timeout: a
    /// tool's or a snapshot's write, or an index being built after opening (see
    /// [`Store::missing_indexes`]). The same write will work later.
    Busy,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            // Blobs and snapshots say what they are ("blob <hash>"); a bare id is a document.
            Error::NotFound(what) if what.contains(' ') => write!(f, "no {what}"),
            Error::NotFound(id) => write!(f, "no document {id}"),
            Error::Invalid(why) => f.write_str(why),
            Error::Sqlite(e) => write!(f, "database: {e}"),
            Error::Loro(e) => write!(f, "document state: {e}"),
            Error::Io(e) => write!(f, "file: {e}"),
            Error::NoRoom(why) => f.write_str(why),
            Error::Denied(why) => f.write_str(why),
            Error::TooBig { most } => write!(
                f,
                "the answer is over {most} bytes, the most a message holds; ask for fewer documents \
                 (`limit`, then `offset`) or only some `fields`"
            ),
            Error::Busy => {
                f.write_str("the database is busy (another connection is writing); try again shortly")
            }
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Error {
        match e.sqlite_error_code() {
            Some(rusqlite::ErrorCode::DatabaseBusy) => Error::Busy,
            _ => Error::Sqlite(e),
        }
    }
}

impl From<loro::LoroError> for Error {
    fn from(e: loro::LoroError) -> Error {
        Error::Loro(e.to_string())
    }
}

impl From<loro::LoroEncodeError> for Error {
    fn from(e: loro::LoroEncodeError) -> Error {
        Error::Loro(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

fn invalid<T>(why: impl Into<String>) -> Result<T> {
    Err(Error::Invalid(why.into()))
}

/// A database file smaller than this builds its missing schema indexes as it
/// opens. Building one reads every document, so a bigger database builds them
/// after it's serving (see [`Store::missing_indexes`]): 64 MiB is about five
/// seconds at the 12 MB/s a Pi 4 reads its SD card at.
pub const BUILD_INDEXES_AT_OPEN_BELOW: u64 = 64 * 1024 * 1024;

/// How long a write waits for another connection's write lock before failing as
/// [`Error::Busy`]: rusqlite's default, long enough to ride out another
/// connection's short write (a test's or a tool's).
const BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// The same while an index is being built on another connection (see
/// [`Store::building_index`]), which holds the lock for minutes: waiting longer
/// would stall the store's thread, and every read queued behind the write, for
/// nothing.
const BUILDING_BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(250);

pub struct Store {
    conn: Connection,
    /// This device's Loro peer id, chosen when the database was created.
    peer: u64,
    /// While [`Store::guarded`] runs: what written documents must match.
    guard: Option<Map<String, Value>>,
    /// The schema indexes there should be.
    indexes: Vec<schemas::Index>,
    /// Schema indexes left to build after opening (see [`Store::missing_indexes`]).
    missing_indexes: Vec<schemas::Index>,
    /// Checkpoints the write-ahead log, once asked to (see [`checkpoint`]).
    checkpointer: Option<checkpoint::Checkpointer>,
    /// Documents other devices erased, as [`Store::sync_import`] hears of them, and the
    /// blobs they used: [`let_go`] sees to their files.
    erased: sync::ErasedElsewhere,
}

impl Store {
    /// Open the database at `path`, creating it if needed.
    pub fn open(path: &Path) -> Result<Store> {
        Store::open_with(path, &schemas::wanted()?, BUILD_INDEXES_AT_OPEN_BELOW)
    }

    /// [`Store::open`], with these schema indexes (rather than [`schemas::wanted`]),
    /// built as it opens only if the file is smaller than `build_below` bytes. For
    /// tests: [`Store::open`] drops any index the system schemas don't list.
    pub fn open_with(path: &Path, indexes: &[schemas::Index], build_below: u64) -> Result<Store> {
        reclaim::remove_unfinished_copy(path);
        Store::init(connect(path)?, indexes, build_below)
    }

    /// A database that lives only as long as this value, for tests. Its indexes are
    /// always built as it opens: nothing else can reach it to build them later.
    pub fn open_in_memory() -> Result<Store> {
        Store::init(Connection::open_in_memory()?, &schemas::wanted()?, u64::MAX)
    }

    /// The database at `path`, which a store has open, on another connection that
    /// can only read. For the time of [`Store::begin_read`] to [`Store::end_read`] it
    /// reads the database as it was at the first of the reads, whatever is written.
    pub fn open_reader(path: &Path) -> Result<Store> {
        // Not created if it isn't there, but a reader writes to the log's index.
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        bodies::add_function(&conn)?;
        // Temporary, but writes all the same. A store makes the table as it opens;
        // this is for a tool reading a database from before there was one.
        if !conn.table_exists(None, "bodies")? {
            conn.execute_batch(&format!("CREATE TEMP TABLE {};", bodies::TABLE))?;
        }
        sql::make_views(&conn)?;
        conn.pragma_update(None, "query_only", true)?;
        let peer = read_peer(&conn)?;
        Ok(Store {
            conn,
            peer,
            guard: None,
            indexes: Vec::new(),
            missing_indexes: Vec::new(),
            checkpointer: None,
            erased: Default::default(),
        })
    }

    pub fn begin_read(&self) -> Result<()> {
        Ok(self.conn.execute_batch("BEGIN")?)
    }

    pub fn end_read(&self) -> Result<()> {
        Ok(self.conn.execute_batch("COMMIT")?)
    }

    fn init(conn: Connection, indexes: &[schemas::Index], build_below: u64) -> Result<Store> {
        conn.pragma_update(None, "foreign_keys", true)?;
        bodies::add_function(&conn)?;
        migrate(&conn)?;
        let mut missing = schemas::prune_indexes(&conn, indexes)?;
        if !missing.is_empty() && file_bytes(&conn)? < build_below {
            for index in missing.drain(..) {
                schemas::build_index(&conn, &index)?;
            }
        }
        let peer = read_peer(&conn)?;
        let indexes = indexes.to_vec();
        let store = Store {
            conn,
            peer,
            guard: None,
            indexes,
            missing_indexes: missing,
            checkpointer: None,
            erased: Default::default(),
        };
        store.optimize()?;
        Ok(store)
    }

    /// Checkpoint the write-ahead log on a thread of its own from now on, rather than
    /// inside whichever commit fills it (see [`checkpoint`]). An in-memory store has
    /// no log.
    pub fn checkpoint_in_background(&mut self, limits: checkpoint::Limits) -> Result<()> {
        let Some(path) = self.conn.path().filter(|p| !p.is_empty()) else { return Ok(()) };
        let checkpointer = checkpoint::Checkpointer::start(Path::new(path), limits)
            .map_err(|e| Error::Io(format!("starting the checkpoint thread: {e}")))?;
        checkpointer.attach(&mut self.conn)?;
        self.checkpointer = Some(checkpointer);
        Ok(())
    }

    /// The schema indexes the database was too big to build as it opened. Until
    /// they're built, queries on their fields are still answered, just without
    /// them (a scan of the type's documents). Build each on a connection of its
    /// own from [`Store::index_builder`], inside [`Store::building_index`], then
    /// tell the store with [`Store::index_built`].
    pub fn missing_indexes(&self) -> &[schemas::Index] {
        &self.missing_indexes
    }

    /// A connection of its own to this store's file, to build missing indexes on
    /// while the store keeps answering. None for an in-memory store.
    pub fn index_builder(&self) -> Result<Option<schemas::IndexBuilder>> {
        let Some(path) = self.conn.path().filter(|p| !p.is_empty()) else { return Ok(None) };
        let conn = Connection::open(path)?;
        // A store write holds the lock for a fraction of a millisecond; wait those out.
        conn.busy_timeout(std::time::Duration::from_secs(30))?;
        Ok(Some(schemas::IndexBuilder { conn }))
    }

    /// Say an index is (or is no longer) being built on another connection. While
    /// one is, writes give up on the lock after 250 ms rather than 5 s, failing
    /// as [`Error::Busy`].
    pub fn building_index(&self, building: bool) -> Result<()> {
        self.conn.busy_timeout(if building { BUILDING_BUSY_TIMEOUT } else { BUSY_TIMEOUT })?;
        Ok(())
    }

    /// `index` has been built on another connection: gather statistics on it, so
    /// the query planner knows when it's worth using, and stop listing it missing.
    pub fn index_built(&mut self, index: &schemas::Index) -> Result<()> {
        self.missing_indexes.retain(|i| i != index);
        // It has no statistics yet, so this reads it, and any others that need it.
        self.exact_stats()
    }

    /// Create a document of `doc_type` holding `data`.
    pub fn create(&mut self, doc_type: &str, data: &Map<String, Value>, origin: &str) -> Result<Doc> {
        self.create_in(doc_type, data, origin, None)
    }

    /// Create a document as part of change set `join` (if given), one `origin`
    /// made and nobody has undone, so undoing it undoes them together: everything
    /// one import brought in, say.
    pub fn create_in(
        &mut self,
        doc_type: &str,
        data: &Map<String, Value>,
        origin: &str,
        join: Option<i64>,
    ) -> Result<Doc> {
        let new = self.new_doc(doc_type, data)?;
        let tx = write_tx(&mut self.conn)?;
        let now = now_ms();
        let set = match join {
            Some(set) => joinable(&tx, set, origin)?,
            None => change_set(&tx, now, origin, None)?,
        };
        let doc = insert(&tx, doc_type, &new, now, origin, set, self.guard.as_ref())?;
        tx.commit()?;
        Ok(doc)
    }

    /// Create a document of `doc_type` for each of `all`, in one change set: all of them, or
    /// none if one can't be. Far less is written than for one at a time, as neighbours in an
    /// index share its pages.
    pub fn create_all(
        &mut self,
        doc_type: &str,
        all: &[Map<String, Value>],
        origin: &str,
    ) -> Result<Vec<Doc>> {
        if all.is_empty() {
            return Ok(Vec::new());
        }
        let new = all.iter().map(|data| self.new_doc(doc_type, data)).collect::<Result<Vec<_>>>()?;
        let tx = write_tx(&mut self.conn)?;
        let now = now_ms();
        let set = change_set(&tx, now, origin, None)?;
        let docs = new
            .iter()
            .map(|d| insert(&tx, doc_type, d, now, origin, set, self.guard.as_ref()))
            .collect::<Result<_>>()?;
        tx.commit()?;
        Ok(docs)
    }

    fn new_doc(&self, doc_type: &str, data: &Map<String, Value>) -> Result<LoroDoc> {
        if !valid_type(doc_type) {
            return invalid(format!("not a document type: {doc_type:?}"));
        }
        let doc = self.new_loro()?;
        loro_json::create(&doc, data, schemas::text_fields(doc_type), schemas::whole_fields(doc_type))?;
        doc.commit();
        Ok(doc)
    }

    /// Apply a JSON merge patch to document `id`. A patch that changes nothing
    /// writes nothing.
    pub fn update(&mut self, id: &str, patch: &Map<String, Value>, origin: &str) -> Result<Doc> {
        self.update_in(id, patch, origin, None)
    }

    /// Apply a JSON merge patch to document `id` as part of change set `join` (if
    /// given), as [`Store::create_in`] joins one: everything one refresh filled in,
    /// say, undone together.
    pub fn update_in(
        &mut self,
        id: &str,
        patch: &Map<String, Value>,
        origin: &str,
        join: Option<i64>,
    ) -> Result<Doc> {
        let tx = write_tx(&mut self.conn)?;
        let doc = patch_in(&tx, self.peer, id, patch, self.guard.as_ref(), |tx, now| match join {
            Some(set) => joinable(tx, set, origin),
            None => change_set(tx, now, origin, None),
        })?;
        tx.commit()?;
        Ok(doc)
    }

    /// Edit the text at field `path` (dotted keys) of document `id`: at character
    /// `at`, delete `delete` characters, insert `insert`. The field becomes
    /// collaborative text. Returns the change set, or 0 if nothing changed.
    pub fn splice(
        &mut self,
        id: &str,
        path: &str,
        at: usize,
        delete: usize,
        insert: &str,
        origin: &str,
    ) -> Result<i64> {
        let keys: Vec<&str> = path.split('.').collect();
        if keys.iter().any(|k| k.is_empty()) {
            return invalid(format!("not a field path: {path:?}"));
        }
        let peer = self.peer;
        let tx = write_tx(&mut self.conn)?;
        let Some((row, doc_type, _)) = live_row(&tx, id)? else {
            return Err(Error::NotFound(id.into()));
        };
        let doc = load(&tx, row, peer)?;
        let mut before = Before::of(&doc);
        before.frontiers = loro_json::splice(&doc, &keys, at, delete, insert).map_err(Error::Invalid)?;
        if doc.oplog_frontiers() == before.frontiers {
            return Ok(0);
        }
        body_refs::follow(&tx, id, &doc_type, &doc)?;
        let now = now_ms();
        let set = change_set(&tx, now, origin, None)?;
        log_change(&tx, row, &doc_type, &doc, &before, set, now)?;
        check_guard(&tx, row, &doc_type, self.guard.as_ref())?;
        tx.commit()?;
        Ok(set)
    }

    /// The live document `id`.
    pub fn get(&self, id: &str) -> Result<Doc> {
        self.conn
            .query_row(
                &format!(
                    "SELECT d.id, d.type, d.created, d.updated, {}
                     FROM documents d JOIN doc_json ON doc_json.doc = d.doc WHERE d.id = ?1",
                    bodies::whole_columns("doc_json")
                ),
                [id],
                doc_from_row,
            )
            .optional()?
            .ok_or_else(|| Error::NotFound(id.into()))?
    }

    /// Delete document `id`. Its state and history stay; it leaves queries and
    /// search. Returns the change set, which [`Store::undo`] takes to bring it back.
    pub fn delete(&mut self, id: &str, origin: &str) -> Result<i64> {
        let tx = write_tx(&mut self.conn)?;
        let Some((row, doc_type, _)) = live_row(&tx, id)? else { return Err(Error::NotFound(id.into())) };
        let now = now_ms();
        let set = change_set(&tx, now, origin, None)?;
        let doc = load(&tx, row, self.peer)?;
        sync::mark_deleted(&tx, row, &doc_type, &doc, true, set)?;
        delete_row(&tx, row, set, now, &doc.oplog_frontiers())?;
        tx.commit()?;
        Ok(set)
    }

    /// Documents matching `q` (see [`protocol::db`] for the filter language).
    /// Read-only SQL over the views in `allowed` (see [`sql`]).
    pub fn sql(&mut self, query: &str, allowed: &[&str], limit: usize) -> Result<sql::SqlRows> {
        sql::run(&mut self.conn, query, allowed, limit, sql::TIME_LIMIT)
    }

    /// [`Store::sql`], stopped after `time`.
    pub fn sql_within(
        &mut self,
        query: &str,
        allowed: &[&str],
        limit: usize,
        time: std::time::Duration,
    ) -> Result<sql::SqlRows> {
        sql::run(&mut self.conn, query, allowed, limit, time)
    }

    /// The documents matching `q`, parsed: some 20 times the size of their text.
    /// For an answer that may hold many big ones there's [`Store::query_json`].
    pub fn query(&self, q: &Query) -> Result<Vec<Doc>> {
        if !query::sorts(q) {
            return self.read_docs(&query::compile(q)?, &q.fields);
        }
        let rows = self.rows(q)?;
        // One at a time, which keeps their order.
        let mut one = query::Compiled { sql: query::by_row(&q.fields), params: Vec::new() };
        let mut docs = Vec::with_capacity(rows.len());
        for row in rows {
            one.params = vec![row.into()];
            docs.extend(self.read_docs(&one, &q.fields)?);
        }
        Ok(docs)
    }

    /// The documents `compiled` selects, with only `fields` of their data (all, if none).
    fn read_docs(&self, compiled: &query::Compiled, fields: &[String]) -> Result<Vec<Doc>> {
        let mut stmt = self.conn.prepare_cached(&compiled.sql)?;
        let params = rusqlite::params_from_iter(&compiled.params);
        if query::picks(fields) {
            let rows = stmt.query_map(params, |r| picked_from_row(r, fields))?;
            return rows.map(|r| r?).collect();
        }
        let rows = stmt.query_map(params, doc_from_row)?;
        let mut docs: Vec<Doc> = rows.map(|r| r?).collect::<Result<_>>()?;
        if !fields.is_empty() {
            for d in &mut docs {
                d.data.retain(|k, _| fields.iter().any(|f| f == k));
            }
        }
        Ok(docs)
    }

    /// How many documents match `q` (its order, limit and offset aside).
    pub fn count(&self, q: &Query) -> Result<u64> {
        let compiled = query::compile_count(q)?;
        let mut stmt = self.conn.prepare_cached(&compiled.sql)?;
        Ok(stmt.query_row(rusqlite::params_from_iter(&compiled.params), |r| r.get::<_, i64>(0))? as u64)
    }

    /// The database file's size, with its write-ahead log (0 in memory).
    pub fn file_bytes(&self) -> Result<u64> {
        file_bytes(&self.conn)
    }

    /// Every type with live documents, and how many.
    pub fn types(&self) -> Result<std::collections::BTreeMap<String, u64>> {
        let mut stmt = self.conn.prepare_cached("SELECT type, count(*) FROM doc_json GROUP BY type")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u64)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// How many live documents of each type (or only `doc_type`) there are, the
    /// bytes their data and editing state take, and the blobs they refer to.
    pub fn usage(
        &self,
        doc_type: Option<&str>,
    ) -> Result<std::collections::BTreeMap<String, protocol::db::TypeUsage>> {
        let mut out = std::collections::BTreeMap::<String, protocol::db::TypeUsage>::new();
        // One type at a time, with no GROUP BY. Grouped, SQLite may scan doc_state
        // first and sort the rows by type afterwards; its sorter then holds each
        // row's whole JSON and snapshot (the length functions run after sorting),
        // a temporary file as big as the documents. On the Pi that is gigabytes of
        // email in a 921 MB /tmp, and the query failed as "database or disk is
        // full" (2026-12-10). An aggregate with no GROUP BY never sorts, and the
        // CROSS JOIN keeps doc_json first, so `type = ?1` reads its index.
        let types: Vec<String> = match doc_type {
            Some(t) => vec![t.to_owned()],
            None => self
                .conn
                .prepare_cached("SELECT DISTINCT type FROM doc_json")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?,
        };
        let mut stmt = self.conn.prepare_cached(USAGE_SQL)?;
        for t in types {
            let (count, bytes) = stmt.query_row([&t], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
            if count > 0 {
                out.insert(
                    t,
                    protocol::db::TypeUsage { count: count as u64, bytes: bytes as u64, blob_bytes: 0 },
                );
            }
        }
        let mut stmt = self.conn.prepare_cached(
            "SELECT x.type, IFNULL(sum(b.size), 0) FROM
                 (SELECT DISTINCT d.type AS type, r.hash AS hash FROM blob_refs r JOIN doc_json d ON d.doc = r.doc
                  WHERE ?1 IS NULL OR d.type = ?1) x
             JOIN blobs b ON b.hash = x.hash GROUP BY x.type",
        )?;
        let rows = stmt.query_map([doc_type], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        for row in rows {
            let (t, bytes) = row?;
            out.entry(t).or_default().blob_bytes = bytes as u64;
        }
        Ok(out)
    }

    /// Counts for `stats`: (documents, types, change sets, blobs, blob bytes).
    pub fn counts(&self) -> Result<(u64, u64, u64, u64, u64)> {
        let one =
            |sql: &str| -> Result<u64> { Ok(self.conn.query_row(sql, [], |r| r.get::<_, i64>(0))? as u64) };
        Ok((
            one("SELECT count(*) FROM doc_json")?,
            one("SELECT count(DISTINCT type) FROM doc_json")?,
            one("SELECT count(*) FROM change_sets")?,
            one("SELECT count(*) FROM blobs")?,
            one("SELECT IFNULL(sum(size), 0) FROM blobs")?,
        ))
    }

    /// The Loro document behind `id`, rebuilt from its snapshot and logged updates.
    /// For tests and the history API.
    pub fn loro(&self, id: &str) -> Result<LoroDoc> {
        let row: i64 = self
            .conn
            .query_row("SELECT doc FROM documents WHERE id = ?1", [id], |r| r.get(0))
            .optional()?
            .ok_or_else(|| Error::NotFound(id.into()))?;
        // One moment for all it reads, unless that's so already (`begin_read`).
        let _tx = self.conn.is_autocommit().then(|| self.conn.unchecked_transaction()).transpose()?;
        load(&self.conn, row, self.peer)
    }

    /// Refresh SQLite's statistics where they look stale (`PRAGMA optimize`), so the
    /// planner picks the right expression index. Without them it prefers an index
    /// that avoids sorting, even when another would skip almost every row. Cheap
    /// when nothing changed; dbd runs it at startup and hourly.
    pub fn optimize(&self) -> Result<()> {
        // 0x10000: check every table, not only those this connection has queried;
        // 0x10: sample at most 2000 rows of each index (SQLite's analysis limit);
        // 0x2: analyze the tables that have grown or shrunk tenfold, or have an
        // index with no statistics. Without 0x10 that ANALYZE reads every index of
        // the table: about 900 MB, a minute, for doc_json on the Pi.
        self.conn.execute_batch("PRAGMA optimize = 0x10012")?;
        self.exact_stats()
    }

    /// Count `doc_json`'s indexes exactly, after sampling left them guessing.
    ///
    /// Sampled at 2000 rows, `doc_json_type`'s statistics said a type has about 400
    /// documents where the Pi's database had 28,000 emails (2026-12-10). Scanning
    /// a type then looked cheaper than any index lookup with a few values, so
    /// SQLite read every email for `gmailId $in [100 ids]`: 90 s. This index is
    /// small (a type name and a row id per document), so reading all of it is cheap.
    ///
    /// The schema indexes had it worse: about 126 documents to a type, and the same
    /// 126 to a sender or a thread, as if those narrowed nothing (2026-12-22). So
    /// SQLite read every email for the newest one, or for one sender's. They take
    /// longer to read (20 MB in all on the Pi: 1.2 s from its card, 0.2 s from
    /// memory), so only those whose counts are off are read.
    fn exact_stats(&self) -> Result<()> {
        let limit: i64 = self.conn.query_row("PRAGMA analysis_limit", [], |r| r.get(0))?;
        let counted = self.count_indexes();
        self.conn.execute_batch(&format!("PRAGMA analysis_limit = {limit}"))?;
        counted
    }

    /// [`Store::exact_stats`], leaving `analysis_limit` changed.
    fn count_indexes(&self) -> Result<()> {
        // No limit: also samples of how many documents each type has (sqlite_stat4).
        self.conn.execute_batch("PRAGMA analysis_limit = 0; ANALYZE doc_json_type;")?;
        // How many documents each type has.
        let types: HashMap<String, u64> = self
            .conn
            .prepare("SELECT type, count(*) FROM doc_json GROUP BY type")?
            .query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)))?
            .collect::<rusqlite::Result<_>>()?;
        let Some((all, per_type)) = self.index_stat("doc_json_type")? else { return Ok(()) };
        // A limit too high to reach counts every row but takes no samples. Those
        // are of the indexed values, which SQLite reads the documents for: some 24
        // whole emails for each index.
        self.conn.execute_batch(&format!("PRAGMA analysis_limit = {}", i32::MAX))?;
        let mut guessed = false;
        // One that isn't built yet is counted once it is.
        for index in self.indexes.iter().filter(|i| !self.missing_indexes.contains(i)) {
            let held: Vec<u64> = index.types.iter().filter_map(|t| types.get(t)).copied().collect();
            let stat = self.index_stat(&index.name)?;
            if held.is_empty() {
                // ANALYZE says nothing of an empty index, and `PRAGMA optimize` reads all
                // of a table's again as long as one has no statistics. A guess, for when
                // the first documents come: as many as other types have, with few alike.
                if !stat.is_some_and(|(r, t)| about(r, all) && about(t, per_type)) {
                    let guess = format!("{all} {per_type} {}", per_type / 100 + 1);
                    self.conn.execute("DELETE FROM sqlite_stat1 WHERE idx = ?1", [&index.name])?;
                    self.conn.execute(
                        "INSERT INTO sqlite_stat1 VALUES ('doc_json', ?1, ?2)",
                        [&index.name, &guess],
                    )?;
                    guessed = true;
                }
                continue;
            }
            let rows: u64 = held.iter().sum();
            let per_type = rows.div_ceil(held.len() as u64);
            if !stat.is_some_and(|(r, t)| about(r, rows) && about(t, per_type)) {
                self.conn.execute_batch(&format!("ANALYZE \"{}\"", index.name))?;
            }
        }
        if guessed {
            // Have SQLite read what was written there.
            self.conn.execute_batch("ANALYZE sqlite_schema")?;
        }
        Ok(())
    }

    /// What the planner's statistics say of an index on `doc_json` led by the type:
    /// its rows, and how many a type has on average. None if it has none.
    fn index_stat(&self, name: &str) -> Result<Option<(u64, u64)>> {
        let stat: Option<String> = self
            .conn
            .query_row("SELECT stat FROM sqlite_stat1 WHERE tbl = 'doc_json' AND idx = ?1", [name], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(stat.and_then(|s| {
            let mut numbers = s.split(' ').map_while(|n| n.parse().ok());
            Some((numbers.next()?, numbers.next()?))
        }))
    }

    /// Whether live document `id`'s JSON copy (what queries see) still equals its
    /// Loro document (the source of truth).
    pub fn verify(&self, id: &str) -> Result<bool> {
        let stored = self.get(id)?.data;
        Ok(loro_json::read(&self.loro(id)?) == stored)
    }

    /// Run `write` with a guard: every document it creates or changes must match
    /// `filter` once changed, or the change is rolled back and refused with
    /// [`Error::Denied`]. The check runs inside the write's transaction, against
    /// exactly what would be committed.
    pub fn guarded<T>(
        &mut self,
        filter: Map<String, Value>,
        write: impl FnOnce(&mut Store) -> Result<T>,
    ) -> Result<T> {
        let outer = self.guard.replace(filter);
        let result = write(self);
        self.guard = outer;
        result
    }

    /// Whether live document `id` matches `filter`. `NotFound` if there's none.
    pub fn matches(&self, id: &str, filter: &Map<String, Value>) -> Result<bool> {
        let (row, doc_type): (i64, String) = self
            .conn
            .query_row("SELECT doc, type FROM documents WHERE id = ?1 AND deleted IS NULL", [id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?
            .ok_or_else(|| Error::NotFound(id.into()))?;
        let q = Query { filter: filter.clone(), ..Query::all(doc_type) };
        self.any_match(&q, &[row])
    }

    /// Live document `id`'s type, without reading the document: what a
    /// permission check needs, cheaply (an email's JSON can be 50 KB).
    pub fn type_of(&self, id: &str) -> Result<String> {
        self.conn
            .query_row("SELECT type FROM documents WHERE id = ?1 AND deleted IS NULL", [id], |r| r.get(0))
            .optional()?
            .ok_or_else(|| Error::NotFound(id.into()))
    }

    /// Who created document `id` (live or deleted), if the store knows.
    pub fn creator(&self, id: &str) -> Result<Option<String>> {
        self.conn
            .query_row("SELECT creator FROM documents WHERE id = ?1", [id], |r| r.get(0))
            .optional()?
            .ok_or_else(|| Error::NotFound(id.into()))
    }

    /// Run `sql` and return its rows' first column, for tests and `--explain`.
    /// This device's Loro peer id, which also names its backups.
    pub fn peer(&self) -> u64 {
        self.peer
    }

    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    fn new_loro(&self) -> Result<LoroDoc> {
        let doc = LoroDoc::new();
        doc.set_peer_id(self.peer)?;
        Ok(doc)
    }
}

/// One type's live documents for [`Store::usage`]: how many, and the bytes of
/// their JSON, bodies kept apart, Loro snapshots and logged changes.
///
/// octet_length, not length: the bytes, which SQLite has without reading each
/// document (length counts a text's characters, reading all of it: 85 s for the
/// Pi's 1.3 GB of email, against 7 s). maild asks after every sync.
pub(crate) const USAGE_SQL: &str = "SELECT count(*),
        IFNULL(sum(octet_length(j.json)), 0) + IFNULL(sum(length(s.snapshot)), 0)
        + IFNULL(sum((SELECT IFNULL(sum(length(c.bytes)), 0) FROM changes c WHERE c.doc = j.doc)), 0)
        + IFNULL(sum((SELECT length(b.fields) FROM bodies b WHERE b.doc = j.doc)), 0)
    FROM doc_json j CROSS JOIN doc_state s ON s.doc = j.doc
    WHERE j.type = ?1";

/// Whether a count in the statistics is within a tenth of what it should be.
fn about(count: u64, actual: u64) -> bool {
    count.abs_diff(actual) <= actual / 10
}

/// A connection to the database file at `path`, set up as the store uses it.
fn connect(path: &Path) -> Result<Connection> {
    let mut conn = Connection::open(path)?;
    spent::follow(&mut conn)?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", true)?;
    bodies::add_function(&conn)?;
    Ok(conn)
}

/// Document `doc`'s data as it was at `version`. A trimmed document (a shallow
/// one, see `reclaim`) can't be forked at a version, only forked and checked out.
fn data_at(doc: &LoroDoc, version: &Frontiers) -> Result<Map<String, Value>> {
    if doc.shallow_since_frontiers().is_empty() {
        return Ok(loro_json::read(&doc.fork_at(version)?));
    }
    let fork = doc.fork();
    fork.checkout(version)?;
    Ok(loro_json::read(&fork))
}

/// Begin a transaction that writes, taking the write lock before it reads
/// (`BEGIN IMMEDIATE`). A deferred transaction reads first and takes the lock at
/// its first write; in WAL mode, if another connection committed in between,
/// what it read is stale and SQLite fails the write as busy at once, without
/// waiting out the busy timeout. Taken up front, the lock is waited for.
pub(crate) fn write_tx(conn: &mut Connection) -> rusqlite::Result<Transaction<'_>> {
    conn.transaction_with_behavior(TransactionBehavior::Immediate)
}

/// A live document's row number, type and creation time.
fn live_row(tx: &Transaction, id: &str) -> Result<Option<(i64, String, i64)>> {
    Ok(tx
        .query_row("SELECT doc, type, created FROM documents WHERE id = ?1 AND deleted IS NULL", [id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()?)
}

fn load(tx: &Connection, row: i64, peer: u64) -> Result<LoroDoc> {
    let snapshot: Vec<u8> =
        tx.query_row("SELECT snapshot FROM doc_state WHERE doc = ?1", [row], |r| r.get(0))?;
    let mut parts = vec![snapshot];
    let mut stmt = tx.prepare_cached("SELECT bytes FROM changes WHERE doc = ?1 ORDER BY seq")?;
    for bytes in stmt.query_map([row], |r| r.get::<_, Vec<u8>>(0))? {
        parts.push(bytes?);
    }
    let doc = LoroDoc::new();
    doc.import_batch(&parts)?;
    doc.set_peer_id(peer)?;
    Ok(doc)
}

/// Fold the logged updates into a new snapshot. Loro keeps the full history inside
/// the snapshot, so nothing is lost.
fn compact(tx: &Transaction, row: i64, doc: &LoroDoc) -> Result<()> {
    tx.execute(
        "UPDATE doc_state SET snapshot = ?2, updates = 0 WHERE doc = ?1",
        params![row, doc.export(ExportMode::Snapshot)?],
    )?;
    tx.execute("DELETE FROM changes WHERE doc = ?1", [row])?;
    Ok(())
}

/// The database's schema version (`PRAGMA user_version`).
fn schema_version(conn: &Connection) -> Result<i64> {
    Ok(conn.pragma_query_value(None, "user_version", |r| r.get(0))?)
}

/// Bring `conn`'s schema up to [`SCHEMA_VERSION`], creating it if it's empty.
fn migrate(conn: &Connection) -> Result<()> {
    let version = schema_version(conn)?;
    if version > bodies::VERSION {
        return invalid(format!(
            "database schema version {version} is newer than this build ({})",
            bodies::VERSION
        ));
    }
    // Not versions of their own: with no rows they change nothing for a build that
    // doesn't know them, so going back to one still works.
    if version > 0 {
        conn.execute_batch(&format!("CREATE TABLE IF NOT EXISTS {};", bodies::TABLE))?;
        conn.execute_batch(refs::ABSENT)?;
        conn.execute_batch(erase::ERASED)?;
        conn.execute_batch(erase::LEAVING)?;
        conn.execute_batch(timeline::RUNS)?;
    }
    if version >= SCHEMA_VERSION {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    if version == 0 {
        tx.execute_batch(SCHEMA)?;
        tx.execute_batch(&format!("CREATE TABLE {};", bodies::TABLE))?;
        tx.execute_batch(refs::ABSENT)?;
        tx.execute_batch(erase::ERASED)?;
        tx.execute_batch(erase::LEAVING)?;
        tx.execute_batch(timeline::RUNS)?;
        // The random half of a UUIDv7: unique enough to tell devices apart.
        let peer = uuid::Uuid::now_v7().as_u64_pair().1 >> 1;
        tx.execute("INSERT INTO meta (key, value) VALUES ('peer', ?1)", [peer as i64])?;
    }
    for migration in &MIGRATIONS[(version.max(1) - 1) as usize..] {
        tx.execute_batch(migration)?;
    }
    if (1..3).contains(&version) {
        refs::backfill(&tx)?;
    }
    if (3..5).contains(&version) {
        retention::backfill(&tx, read_peer(&tx)?)?;
    }
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    tx.commit()?;
    Ok(())
}

fn read_peer(conn: &Connection) -> Result<u64> {
    let peer: i64 = conn.query_row("SELECT value FROM meta WHERE key = 'peer'", [], |r| r.get(0))?;
    Ok(peer as u64)
}

/// Refuse the write in `tx` if document `row` no longer matches `guard`.
fn check_guard(tx: &Transaction, row: i64, doc_type: &str, guard: Option<&Map<String, Value>>) -> Result<()> {
    let Some(filter) = guard else { return Ok(()) };
    let q = Query { filter: filter.clone(), ..Query::all(doc_type) };
    let probe = query::compile_probe(&q, &[row])?;
    let ok = tx.prepare_cached(&probe.sql)?.exists(rusqlite::params_from_iter(&probe.params))?;
    if ok {
        Ok(())
    } else {
        Err(Error::Denied(format!("the {doc_type} would be outside what this app may write")))
    }
}

/// Change set `set`, if `origin` may add to it: it made it, it isn't an undo,
/// and it hasn't been undone.
fn joinable(tx: &Transaction, set: i64, origin: &str) -> Result<i64> {
    let found: Option<(String, Option<i64>)> = tx
        .query_row("SELECT origin, undoes FROM change_sets WHERE id = ?1", [set], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?;
    let undone: bool =
        tx.query_row("SELECT EXISTS (SELECT 1 FROM change_sets WHERE undoes = ?1)", [set], |r| r.get(0))?;
    match found {
        None => invalid(format!("no change set {set}")),
        Some((by, _)) if by != origin => invalid(format!("change set {set} is {by}'s, not {origin}'s")),
        Some((_, Some(_))) => invalid(format!("change set {set} is an undo")),
        Some(_) if undone => invalid(format!("change set {set} has been undone")),
        Some(_) => Ok(set),
    }
}

/// Write a new document, made in change set `set`.
fn insert(
    tx: &Transaction,
    doc_type: &str,
    doc: &LoroDoc,
    now: i64,
    origin: &str,
    set: i64,
    guard: Option<&Map<String, Value>>,
) -> Result<Doc> {
    let id = uuid::Uuid::now_v7().to_string();
    body_refs::follow(tx, &id, doc_type, doc)?;
    let json = checked_json(doc)?;
    tx.execute(
        "INSERT INTO documents (id, type, created, updated, creator) VALUES (?1, ?2, ?3, ?3, ?4)",
        params![id, doc_type, now, origin],
    )?;
    let row = tx.last_insert_rowid();
    tx.execute(
        "INSERT INTO doc_state (doc, snapshot) VALUES (?1, ?2)",
        params![row, doc.export(ExportMode::Snapshot)?],
    )?;
    record_version(tx, row, set, Kind::Create, &Frontiers::default(), &doc.oplog_frontiers())?;
    write_views(tx, row, doc_type, &json, false)?;
    retention::record_blobs(tx, row, set)?;
    check_guard(tx, row, doc_type, guard)?;
    Ok(Doc { id, doc_type: doc_type.into(), created: now, updated: now, data: loro_json::read(doc) })
}

/// Apply a JSON merge patch to document `id`; if that changes it, as part of the change
/// set `set` gives for the time.
fn patch_in(
    tx: &Transaction,
    peer: u64,
    id: &str,
    patch: &Map<String, Value>,
    guard: Option<&Map<String, Value>>,
    set: impl FnOnce(&Transaction, i64) -> Result<i64>,
) -> Result<Doc> {
    let Some((row, doc_type, created)) = live_row(tx, id)? else {
        return Err(Error::NotFound(id.into()));
    };
    let doc = load(tx, row, peer)?;
    let mut before = Before::of(&doc);
    let texts = schemas::text_fields(&doc_type);
    // Undo goes back to after this, as it does for a splice.
    loro_json::make_patched_text(&doc, patch, texts)?;
    doc.commit();
    before.frontiers = doc.oplog_frontiers();
    loro_json::merge(&loro_json::data(&doc), patch, texts, schemas::whole_fields(&doc_type))?;
    doc.commit();
    let mut updated: i64 =
        tx.query_row("SELECT updated FROM documents WHERE doc = ?1", [row], |r| r.get(0))?;
    if doc.oplog_vv() != before.vv {
        updated = now_ms();
        body_refs::follow(tx, id, &doc_type, &doc)?;
        let set = set(tx, updated)?;
        log_change(tx, row, &doc_type, &doc, &before, set, updated)?;
        check_guard(tx, row, &doc_type, guard)?;
    }
    Ok(Doc { id: id.into(), doc_type, created, updated, data: loro_json::read(&doc) })
}

fn change_set(tx: &Transaction, at: i64, origin: &str, undoes: Option<i64>) -> Result<i64> {
    tx.execute(
        "INSERT INTO change_sets (at, origin, undoes) VALUES (?1, ?2, ?3)",
        params![at, origin, undoes],
    )?;
    Ok(tx.last_insert_rowid())
}

/// What a change does to a document, as recorded in `doc_versions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Create,
    Update,
    Delete,
    Restore,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Create => "create",
            Kind::Update => "update",
            Kind::Delete => "delete",
            Kind::Restore => "restore",
        }
    }

    fn parse(text: &str) -> Result<Kind> {
        Ok(match text {
            "create" => Kind::Create,
            "update" => Kind::Update,
            "delete" => Kind::Delete,
            "restore" => Kind::Restore,
            other => return invalid(format!("unknown change kind {other:?} in the database")),
        })
    }
}

fn record_version(
    tx: &Transaction,
    row: i64,
    set: i64,
    kind: Kind,
    before: &Frontiers,
    after: &Frontiers,
) -> Result<()> {
    // A counter rather than max(seq) + 1, so thinning history never frees a number.
    let seq: i64 = tx.query_row(
        "UPDATE meta SET value = value + 1 WHERE key = 'version_seq' RETURNING value",
        [],
        |r| r.get(0),
    )?;
    tx.execute(
        "INSERT INTO doc_versions (doc, change_set, kind, before, after, seq) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![row, set, kind.as_str(), before.encode(), after.encode(), seq],
    )?;
    Ok(())
}

/// The size of `conn`'s database file, with its write-ahead log (0 in memory).
fn file_bytes(conn: &Connection) -> Result<u64> {
    let path: String =
        conn.query_row("SELECT file FROM pragma_database_list WHERE name = 'main'", [], |r| r.get(0))?;
    if path.is_empty() {
        return Ok(0);
    }
    let size = |p: String| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    Ok(size(path.clone()) + size(format!("{path}-wal")))
}

/// A document's version before an edit, to log the edit's update and record it.
struct Before {
    vv: loro::VersionVector,
    frontiers: Frontiers,
}

impl Before {
    fn of(doc: &LoroDoc) -> Before {
        Before { vv: doc.oplog_vv(), frontiers: doc.oplog_frontiers() }
    }
}

/// Log the edit made to `doc` since `before` as part of change set `set`: its Loro
/// update, its version, the new JSON copy and search row.
fn log_change(
    tx: &Transaction,
    row: i64,
    doc_type: &str,
    doc: &LoroDoc,
    before: &Before,
    set: i64,
    at: i64,
) -> Result<()> {
    let json = checked_json(doc)?;
    log_state(tx, row, doc, &before.vv, set)?;
    tx.execute("UPDATE documents SET updated = ?2 WHERE doc = ?1", params![row, at])?;
    record_version(tx, row, set, Kind::Update, &before.frontiers, &doc.oplog_frontiers())?;
    write_views(tx, row, doc_type, &json, true)?;
    retention::record_blobs(tx, row, set)
}

/// Log the Loro update that took `doc` from `before` to its version as part of
/// change set `set`, folding the log into a snapshot once it's long. Only the
/// state: the caller records the version and rewrites the views.
fn log_state(
    tx: &Transaction,
    row: i64,
    doc: &LoroDoc,
    before: &loro::VersionVector,
    set: i64,
) -> Result<()> {
    let bytes = doc.export(ExportMode::updates(before))?;
    tx.execute("INSERT INTO changes (doc, change_set, bytes) VALUES (?1, ?2, ?3)", params![row, set, bytes])?;
    let logged: i64 = tx.query_row(
        "UPDATE doc_state SET updates = updates + 1 WHERE doc = ?1 RETURNING updates",
        [row],
        |r| r.get(0),
    )?;
    if logged >= COMPACT_AFTER {
        compact(tx, row, doc)?;
    }
    Ok(())
}

/// Take a document out of queries and search, keeping its state.
fn delete_row(tx: &Transaction, row: i64, set: i64, at: i64, version: &Frontiers) -> Result<()> {
    tx.execute("UPDATE documents SET deleted = ?2, updated = ?2 WHERE doc = ?1", params![row, at])?;
    tx.execute("DELETE FROM doc_json WHERE doc = ?1", [row])?;
    bodies::delete(tx, row)?;
    tx.execute("DELETE FROM fts WHERE rowid = ?1", [row])?;
    find::delete(tx, row)?;
    // The deleted state still refers to its blobs, for undo.
    record_version(tx, row, set, Kind::Delete, version, version)?;
    retention::record_blobs(tx, row, set)?;
    refs::clear(tx, row)
}

/// Bring a deleted document back into queries and search.
fn restore_row(tx: &Transaction, row: i64, doc_type: &str, doc: &LoroDoc, set: i64, at: i64) -> Result<()> {
    let json = checked_json(doc)?;
    tx.execute("UPDATE documents SET deleted = NULL, updated = ?2 WHERE doc = ?1", params![row, at])?;
    let version = doc.oplog_frontiers();
    record_version(tx, row, set, Kind::Restore, &version, &version)?;
    write_views(tx, row, doc_type, &json, false)?;
    retention::record_blobs(tx, row, set)
}

/// The document's JSON copy, refusing ones too big to store.
fn checked_json(doc: &LoroDoc) -> Result<Value> {
    let json = Value::Object(loro_json::read(doc));
    let len = serde_json::to_vec(&json).map(|v| v.len()).unwrap_or(usize::MAX);
    if len > MAX_DOC_BYTES {
        return invalid(format!("document is {len} bytes; the most is {MAX_DOC_BYTES} (use a blob)"));
    }
    Ok(json)
}

/// Write everything derived from a live document's data: its JSON copy, search and
/// title rows, links and blob references. Checks the data against its type's system schema, if
/// it has one, and its links and blob references, first.
fn write_views(tx: &Transaction, row: i64, doc_type: &str, json: &Value, replace: bool) -> Result<()> {
    if let Some(schema) = schemas::get(doc_type) {
        schema.validate(json).map_err(|why| Error::Invalid(format!("not a valid {doc_type}: {why}")))?;
    }
    refs::write(tx, row, json)?;
    bodies::write(tx, row, doc_type, json)?;
    if replace {
        tx.execute("DELETE FROM fts WHERE rowid = ?1", [row])?;
    }
    let mut words = Vec::new();
    loro_json::strings(json, &mut words);
    tx.execute("INSERT INTO fts (rowid, text) VALUES (?1, ?2)", params![row, words.join("\n")])?;
    find::write(tx, row, json, replace)
}

fn doc_from_row(r: &rusqlite::Row) -> rusqlite::Result<Result<Doc>> {
    let data = match bodies::whole(r.get_ref(4)?.as_str()?, r.get_ref(5)?.as_blob_or_null()?) {
        Ok(data) => data,
        Err(e) => return Ok(Err(e)),
    };
    Ok(Ok(Doc { id: r.get(0)?, doc_type: r.get(1)?, created: r.get(2)?, updated: r.get(3)?, data }))
}

/// A row of a query that [`query::picks`] its `fields`: each is a column after the
/// first four.
fn picked_from_row(r: &rusqlite::Row, fields: &[String]) -> rusqlite::Result<Result<Doc>> {
    let mut data = Map::new();
    for (i, field) in fields.iter().enumerate() {
        let Some(json) = r.get_ref(4 + i)?.as_str_or_null()? else { continue };
        match serde_json::from_str(json) {
            Ok(v) => data.insert(field.clone(), v),
            Err(_) => return Ok(invalid("a stored JSON copy has a field that isn't JSON")),
        };
    }
    Ok(Ok(Doc { id: r.get(0)?, doc_type: r.get(1)?, created: r.get(2)?, updated: r.get(3)?, data }))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests;
