//! The database's wire types: documents and queries, as the `db` service takes
//! and returns them.
//!
//! A document is a JSON object of a named type. Its id is a UUIDv7 string, so ids
//! sort by creation time. A query names a type, a filter (`where`) in a small
//! Mongo-style language, an order and a limit:
//!
//! ```json
//! {"type": "Email", "where": {"read": false, "labels": {"$contains": "INBOX"}},
//!  "orderBy": [["date", "desc"]], "limit": 50}
//! ```
//!
//! A filter is an object whose keys are field paths (`from.name`, `items.0`) or
//! `$and`, `$or` and `$not`. A field's value is a JSON scalar to compare equal to,
//! or an object of operators: `$eq`, `$ne`, `$gt`, `$gte`, `$lt`, `$lte`, `$in`,
//! `$nin`, `$exists` and `$contains` (array membership). Comparisons are typed: a
//! number never equals a string or a boolean. `{"field": null}` matches documents
//! where the field is null or missing, and `$ne` matches documents without the field.
//! Top-level `{"$createdBy": "<app id or service>"}` matches the documents that one created,
//! and `{"$created": {"$gte": t}}` (or `$updated`, with `$gt`, `$gte`, `$lt`, `$lte`)
//! the ones made (or last changed) at times `t`, in milliseconds since the Unix epoch.
//!
//! A field whose value is `{"$link": "<id>"}` links to another document, and one
//! whose value is `{"$blob": "<sha-256>"}` refers to a stored blob. Filters follow
//! links: `{"from": {"$link": id}}` matches documents whose `from` field (or a field
//! under it, or an item of it) links to `id`; top-level `{"$linksTo": id}` matches
//! documents with any link to `id`, and `{"$linkedFrom": id}` the documents `id`
//! links to.
//!
//! Documents of a system type (`Email`, `Contact`, ...; see `schemas/`) must match
//! that type's schema; other types are free-form.
//!
//! Apps get only what they may (see [`crate::perm`]): the documents they created,
//! their own `App` document, and what their grants cover. Their queries, searches
//! and live queries see nothing else, and anything else they ask for is answered
//! `permission_denied`, as are writes that would leave a document outside their
//! reach. A system service acting for an app (the compositor, for a field bound
//! in the app's window) adds `"as": "<app id>"` to the params, and is then
//! treated, and recorded, as that app.
//!
//! `"view_as": "<app id>"` reads the database as that app sees it, without
//! acting for it: only [`VIEW_AS_METHODS`] (and `watch`) take it, answered from
//! the app's documents and grants alone, and nothing is recorded as the app.
//! It's for the Inspector, which holds the `inspect_data` capability; system
//! services and tools may use it too. A live query with it ends if the caller
//! loses the capability.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The service name `dbd` claims.
pub const SERVICE: &str = "db";

/// The `db` service's methods.
///
/// | method   | params           | result         |
/// |----------|------------------|----------------|
/// | `create` | [`CreateParams`] | [`Doc`]        |
/// | `create_all` | [`CreateAllParams`] | [`DocsResult`], in the same order |
/// | `get`    | [`IdParams`]     | [`Doc`]        |
/// | `update` | [`UpdateParams`] | [`Doc`]        |
/// | `delete` | [`IdParams`]     | [`UndoResult`] (the change set, to undo it) |
/// | `erase`  | [`EraseParams`]  | [`EraseResult`]: documents gone for good, with their files |
/// | `query`  | [`Query`]        | [`DocsResult`] |
/// | `search` | [`SearchParams`] | [`SearchResult`] |
/// | `find`   | [`FindParams`]   | [`FindResult`]: type-ahead hits, small enough for every keystroke |
/// | `history` | [`IdParams`]    | [`HistoryResult`] |
/// | `at`     | [`AtParams`]     | [`AtResult`]   |
/// | `changes` | [`ChangesParams`] | [`ChangesResult`] |
/// | `undo`   | [`UndoParams`]   | [`UndoResult`] |
/// | `timeline` | [`TimelineParams`] | [`TimelineResult`] |
/// | `deleted` | [`DeletedParams`] | [`DeletedResult`] |
/// | `put_back` | [`PutBackParams`] | [`UndoResult`] (the change set) |
/// | `undo_edits` | [`UndoEditsParams`] | [`UndoResult`] (the change set) |
/// | `watch`  | [`Query`]        | streamed [`WatchEvent`]s |
/// | `links`  | [`IdParams`]     | [`LinksResult`] |
/// | `diff`   | [`DiffParams`]   | [`DiffResult`] |
/// | `schemas` | none            | [`SchemasResult`] |
/// | `types`   | none            | [`TypesResult`] |
/// | `stats`   | none            | [`StatsResult`] |
/// | `usage`   | [`UsageParams`] | [`UsageResult`]: how many documents of each type, and their bytes |
/// | `restore_points` | none     | [`RestorePointsResult`] |
/// | `take_restore_point` | none | [`TakeRestorePointResult`] |
/// | `go_back` | [`GoBackParams`] | [`GoBackResult`] |
/// | `put_blob` | one descriptor | [`BlobInfo`] |
/// | `get_blob` | [`HashParams`] | [`BlobInfo`] and one descriptor |
/// | `blob_info` | [`HashParams`] | [`BlobInfo`] |
/// | `splice`  | [`SpliceParams`] | [`UndoResult`] (the change set) |
/// | `pin`     | [`PinParams`]  | null |
/// | `load`    | none            | [`LoadResult`] (system services) |
/// | `compact` | none            | [`CompactResult`] |
/// | `trim`    | [`TrimParams`]  | [`TrimResult`] |
/// | `vacuum`  | none            | [`VacuumResult`] |
/// | `bodies`  | [`BodiesParams`] | [`BodiesResult`] (system services) |
/// | `cache_blob` | [`CacheBlobParams`] | null |
/// | `cache_usage` | none        | [`CacheUsageResult`] |
/// | `clear_cache` | none        | [`CacheUsageResult`]: what was let go |
/// | `missing_blobs` | [`MissingBlobsParams`] | [`MissingBlobsResult`] |
/// | `sync_types` | none | [`SyncTypes`] (system services) |
/// | `set_sync_types` | [`SyncTypes`] | null (system services) |
/// | `sync_outgoing` | [`SyncOutgoingParams`] | [`SyncOutgoing`] (system services) |
/// | `sync_sent` | [`SyncSentParams`] | null (system services) |
/// | `sync_import` | [`SyncImportParams`] | [`SyncImported`] (system services) |
///
/// A cached blob is a copy of something fetched from elsewhere (a picture from
/// the web in a feed item or an email), stored with `put_blob` and then kept
/// for a document until a time with `cache_blob`, which only system services
/// may call. The document names it by hash as a plain string, not
/// `{"$blob": ...}`, so neither it nor its history keeps the blob: dbd lets it
/// go when it expires (with the daily compaction), or when `clear_cache` is
/// called (by Settings, with the storage capability, as is `cache_usage`). An
/// app may read a cached blob with `get_blob` if it may read a document it's
/// for. `missing_blobs` says which of some hashes aren't stored any more, so an
/// app can tell a picture was let go and ask for it again.
///
/// `create_all` is for system services that bring in a lot: it writes far less to the disk
/// than a `create` for each.
///
/// `delete` keeps a document's history, so it can be undone, and with it the
/// blobs it uses. `erase` can't be undone: the documents go, live or already
/// deleted, with every version, their copies in this device's restore points, and
/// the blobs nothing else needs. An app may erase what it may delete; of deleted
/// documents, those it made or whose type it may change all of. A type this device
/// syncs is refused, since other devices would never hear of it.
///
/// `load` is for system services and tools only. It's answered at once, whatever dbd is
/// in the middle of, so it also says when requests are stuck behind a slow one.
///
/// `compact`, `trim` and `vacuum` are for system services and tools only; an app
/// may `pin` versions of documents it may change. dbd compacts history once a day
/// by itself; `compact` runs it now. Before that, either way, it erases the mail and chat
/// documents ([`crate::mail::TYPES`], [`crate::chat::TYPES`]) deleted over a week ago,
/// which can't be undone.
///
/// Neither frees the space documents take: Loro keeps every value a document
/// ever held, and a deleted document keeps its state. `trim` does, for the
/// documents it matches: it drops their history (and any fields it's told to),
/// keeping only their current state, a batch at a time. Then `vacuum` gives the
/// freed space back to the file system by rewriting the database file, which
/// stops every other request until it's done (minutes, for gigabytes). It fails,
/// changing nothing, without room for the copy or if the copy isn't right. A file
/// it has rewritten shrinks by itself later: after the daily compaction dbd gives
/// back pages freed since, a few at a time.
///
/// `bodies` says whether documents' large fields (`x-bodies` in a type's schema: an
/// email's text and page tree) are kept in the JSON copy that queries read or
/// compressed in a table of their own, and changes which. dbd then moves the ones
/// there are in the background, over minutes, going on after a restart. No answer
/// changes either way. An older system can't open a database with bodies apart
/// until they've been moved back.
///
/// `put_blob` stores the contents of a regular file (or memfd) passed with the
/// request, and `get_blob` answers with a read-only descriptor for the blob.
///
/// `watch` is a live query, sent as a streamed request (`"stream": true`). Its
/// first part is the query's result; each later part is what changed since the
/// one before. Changes made close together arrive as one part. It stays open until
/// the caller cancels it or disconnects.
pub mod method {
    pub const CREATE: &str = "create";
    pub const CREATE_ALL: &str = "create_all";
    pub const GET: &str = "get";
    pub const UPDATE: &str = "update";
    pub const DELETE: &str = "delete";
    pub const ERASE: &str = "erase";
    pub const QUERY: &str = "query";
    pub const SEARCH: &str = "search";
    pub const FIND: &str = "find";
    pub const HISTORY: &str = "history";
    pub const AT: &str = "at";
    pub const CHANGES: &str = "changes";
    pub const UNDO: &str = "undo";
    pub const TIMELINE: &str = "timeline";
    pub const DELETED: &str = "deleted";
    pub const PUT_BACK: &str = "put_back";
    pub const UNDO_EDITS: &str = "undo_edits";
    pub const WATCH: &str = "watch";
    pub const LINKS: &str = "links";
    pub const DIFF: &str = "diff";
    pub const SCHEMAS: &str = "schemas";
    pub const TYPES: &str = "types";
    pub const STATS: &str = "stats";
    pub const USAGE: &str = "usage";
    pub const LOAD: &str = "load";
    pub const RESTORE_POINTS: &str = "restore_points";
    pub const TAKE_RESTORE_POINT: &str = "take_restore_point";
    pub const GO_BACK: &str = "go_back";
    pub const PUT_BLOB: &str = "put_blob";
    pub const GET_BLOB: &str = "get_blob";
    pub const BLOB_INFO: &str = "blob_info";
    pub const SPLICE: &str = "splice";
    pub const PIN: &str = "pin";
    pub const COMPACT: &str = "compact";
    pub const TRIM: &str = "trim";
    pub const VACUUM: &str = "vacuum";
    pub const BODIES: &str = "bodies";
    pub const CACHE_BLOB: &str = "cache_blob";
    pub const CACHE_USAGE: &str = "cache_usage";
    pub const CLEAR_CACHE: &str = "clear_cache";
    pub const MISSING_BLOBS: &str = "missing_blobs";
    /// Params [`super::SqlParams`]. [`super::SqlResult`]: a read-only SQLite
    /// query over the views `emails`, `contacts` and `tracks` (the tables the
    /// on-device model writes SQL for; see `crates/db/src/sql.rs`). An app may
    /// read a view only if it may read every document of its type.
    pub const SQL: &str = "sql";
    pub const SYNC_TYPES: &str = "sync_types";
    pub const SET_SYNC_TYPES: &str = "set_sync_types";
    pub const SYNC_OUTGOING: &str = "sync_outgoing";
    pub const SYNC_SENT: &str = "sync_sent";
    pub const SYNC_IMPORT: &str = "sync_import";
}

/// The methods that take `view_as`, besides `watch`: reading, never changing.
pub const VIEW_AS_METHODS: &[&str] = &[
    method::TYPES,
    method::QUERY,
    method::GET,
    method::SEARCH,
    method::FIND,
    method::HISTORY,
    method::AT,
    method::DIFF,
    method::LINKS,
    method::SCHEMAS,
];

/// Error codes the `db` service sends, besides the broker's `bad_request`.
pub mod code {
    /// No live document has the id.
    pub const NOT_FOUND: &str = "not_found";
    /// The database itself failed (disk, corruption); the request may be fine.
    pub const INTERNAL: &str = "internal";
    /// The database can't take writes for now: another connection kept its
    /// write lock (an index being built after dbd started, say). Reads still
    /// work, and the same write will work later.
    pub const BUSY: &str = "busy";
}

/// The most documents one `create_all` makes.
pub const MAX_CREATE: usize = 200;

/// Params of `create_all`: a document of type `type` for each of `docs`, at most
/// [`MAX_CREATE`]. All of them are made, in one change set, or none if one can't be.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CreateAllParams {
    #[serde(rename = "type")]
    pub doc_type: String,
    /// What each holds.
    pub docs: Vec<Map<String, Value>>,
}

/// Params of `create`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CreateParams {
    #[serde(rename = "type")]
    pub doc_type: String,
    #[serde(default)]
    pub data: Map<String, Value>,
    /// Add the creation to this change set, one the caller made (and nobody has
    /// undone), so they undo together: everything an import brought in, say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_set: Option<i64>,
}

/// The most rows [`method::SQL`] answers, and how many unless asked.
pub const MAX_SQL_ROWS: u32 = 1000;
pub const DEFAULT_SQL_ROWS: u32 = 200;

/// Params of `sql`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SqlParams {
    pub sql: String,
    /// At most this many rows ([`DEFAULT_SQL_ROWS`], at most [`MAX_SQL_ROWS`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// What `sql` found: its columns, and a row of values for each match.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SqlResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    /// There were more rows than the limit.
    pub truncated: bool,
}

/// Params of `get` and `delete`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct IdParams {
    pub id: String,
}

/// The most documents one `erase` takes.
pub const MAX_ERASE: usize = 1000;

/// Params of `erase`: documents to remove for good, live or already deleted, at
/// most [`MAX_ERASE`]. All of them go, or none if one can't.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct EraseParams {
    pub ids: Vec<String>,
    /// Change nothing, and answer with what erasing them now would free.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dry_run: bool,
    /// Erase those of types this device syncs too, from every device that syncs them,
    /// each letting go of their files as it hears. Without it, such a document is refused.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub everywhere: bool,
}

/// Result of `erase`: what went, or would.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct EraseResult {
    pub docs: u64,
    /// Of those, the ones that sync, and so go from the other devices too.
    pub synced: u64,
    /// Bytes freed inside the database, for other documents to use: the file keeps its
    /// size.
    pub bytes: u64,
    /// Blob files nothing else uses, and their bytes: free on the disk some seconds
    /// later, once restore points have let go of the documents.
    pub blobs: u64,
    pub blob_bytes: u64,
}

/// Params of `update`: a JSON merge patch (RFC 7396) for document `id`. A key set
/// to null is removed, an object merges into the object there, and anything else
/// replaces the old value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UpdateParams {
    pub id: String,
    pub patch: Map<String, Value>,
    /// Add the change to this change set, one the caller made (and nobody has
    /// undone), as [`CreateParams::change_set`] does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_set: Option<i64>,
}

/// Params of `search`: documents containing every word of `text`, best first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SearchParams {
    pub text: String,
    /// Only documents of this type.
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub doc_type: Option<String>,
    /// At most this many (default 100, at most 10,000).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// The top-level fields of each document to return in the hit's `data` (none
    /// when empty: a title and a snippet are enough to list it).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<String>,
}

/// Params of `find`: search as the user types. The last word is a prefix unless
/// `text` ends in a space, so "din" finds "dinner". Documents whose title (the
/// first of `title`, `name`, `subject` or `key` that is a non-empty string)
/// matches come first, best first; then documents with the words anywhere, once
/// the prefix has at least [`FIND_BODY_MIN_CHARS`] letters or digits (or, with no
/// prefix, the whole text has).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FindParams {
    pub text: String,
    /// Only documents of these types (all when empty).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<String>,
    /// At most this many hits (default 20, at most 200).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// Top-level fields of each hit's data to send along (none when empty), such
    /// as `from` for an Email, to show beside its title.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<String>,
    /// Notes that have been archived (a TextDocument's `archived`) too: they're left
    /// out otherwise.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub archived: bool,
}

/// The shortest prefix, in letters and digits, `find` looks for in whole
/// documents rather than only titles: shorter ones match too many words to
/// answer quickly (`a*` took a second over 28,000 emails on a Mac).
pub const FIND_BODY_MIN_CHARS: usize = 3;

/// Most hits `find` returns.
pub const MAX_FIND_LIMIT: u32 = 200;

/// Where a `find` hit matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Matched {
    /// In its title.
    Title,
    /// Somewhere else in it.
    Body,
}

/// One document `find` or `search` found: enough to list it, not the whole document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Hit {
    pub id: String,
    #[serde(rename = "type")]
    pub doc_type: String,
    /// When it last changed, in milliseconds since the Unix epoch.
    pub updated: i64,
    pub matched: Matched,
    /// Its title, if it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// For a body hit, a short piece of the text around the first match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
    /// The fields asked for (`fields`) that it has.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub data: Map<String, Value>,
}

/// Result of `find`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FindResult {
    pub hits: Vec<Hit>,
}

/// Result of `search`: hits as `find`'s, each `matched` in its `body` (`search`
/// doesn't look at titles apart).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SearchResult {
    pub docs: Vec<Hit>,
}

/// Result of `query`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DocsResult {
    pub docs: Vec<Doc>,
}

/// A part of `watch`'s streamed answer.
///
/// To keep a list up to date: drop the `removed` ids, replace the `changed`
/// documents, append the `added` ones, and then, if `order` is present, sort the
/// list to match it.
///
/// A result or change too big for one bus message comes as several parts, each
/// but the last with `more` set. Applying them one by one
/// gives the same list as applying the whole, so a caller may ignore `more`; it
/// tells one that waits for the full result (to show a list only once it's all
/// there) to wait for the part without it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum WatchEvent {
    /// The first part: every matching document, in order.
    Initial {
        docs: Vec<Doc>,
        /// The newest change set the result reflects (see `Diff`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        as_of: Option<i64>,
        /// The rest of the result follows, as `Diff`s that add to it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        more: bool,
    },
    /// What changed since the previous part.
    Diff {
        /// The newest change set the result reflects: it includes every change
        /// up to this one. A writer that got a newer change set back from a
        /// write knows this part was made before its write took effect, since
        /// parts and answers to writes can arrive in either order.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        as_of: Option<i64>,
        /// Documents that are now in the result and weren't before.
        added: Vec<Doc>,
        /// Documents still in the result whose contents changed.
        changed: Vec<Doc>,
        /// Ids of documents no longer in the result (deleted, no longer matching,
        /// or pushed past the limit).
        removed: Vec<String>,
        /// Every id in the result, in order. Present whenever the order isn't
        /// just the previous one with the removed ids taken out (so whenever
        /// something was added or moved).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        order: Option<Vec<String>>,
        /// The rest of this change follows in further parts.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        more: bool,
    },
}

/// What a change set did to a document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum ChangeKind {
    Create,
    Update,
    Delete,
    /// Undoing a delete brought it back.
    Restore,
}

/// One change set's effect on one document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct VersionInfo {
    pub change_set: i64,
    /// When, in milliseconds since the Unix epoch.
    pub at: i64,
    /// Who: the service name or app id that made the change.
    pub origin: String,
    pub kind: ChangeKind,
    /// The change set this one undid, if it was an undo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undoes: Option<i64>,
    /// Whether it's undone now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub undone: bool,
    /// Pinned: history compaction never removes it.
    #[serde(default)]
    pub pinned: bool,
}

/// Result of `history`: every change to the document, oldest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HistoryResult {
    pub versions: Vec<VersionInfo>,
}

/// Params of `at`: document `id` as it was just after change set `change_set`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AtParams {
    pub id: String,
    pub change_set: i64,
}

/// Result of `at`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AtResult {
    pub data: Map<String, Value>,
}

/// Params of `changes`: the most recent change sets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ChangesParams {
    /// At most this many (default 100, at most 10,000).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// One write, possibly to several documents.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ChangeSetInfo {
    pub id: i64,
    pub at: i64,
    pub origin: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undoes: Option<i64>,
    /// Ids of the documents it touched.
    pub docs: Vec<String>,
}

/// Result of `changes`, newest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ChangesResult {
    pub change_sets: Vec<ChangeSetInfo>,
}

/// Params of `undo`: revert change set `change_set` with a new change set. Undoing
/// an undo redoes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UndoParams {
    pub change_set: i64,
}

/// Result of `undo`: the change set the undo made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UndoResult {
    pub change_set: i64,
}

/// Params of `timeline`: change sets, newest first, with the documents they touched
/// by title. For system services, tools and apps with the `history` capability.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TimelineParams {
    /// Only change sets before this one: the last page's `next`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<i64>,
    /// At most this many (default 50, at most 200).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// Only those that touched a document of this type.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub doc_type: Option<String>,
    /// Only those this app or service made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// Those system services made too (mail arriving, say), not only apps'.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub system: bool,
}

/// A document a change set touched.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TimelineDoc {
    pub id: String,
    #[serde(rename = "type")]
    pub doc_type: String,
    /// What it's called now (when it was deleted, for a deleted one), if anything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub kind: ChangeKind,
    /// Whether it's deleted now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
}

/// A change set in the timeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TimelineEntry {
    pub id: i64,
    /// When, in milliseconds since the Unix epoch.
    pub at: i64,
    /// Who: the service name or app id that made it.
    pub origin: String,
    /// The change set this one undid, if it was an undo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undoes: Option<i64>,
    /// Whether it's undone now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub undone: bool,
    /// The first few documents it touched.
    pub docs: Vec<TimelineDoc>,
    /// How many it touched in all.
    pub count: u32,
}

/// Result of `timeline`. A page can have fewer entries than asked for, even none,
/// and still have a `next`: one request looks at only so many change sets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TimelineResult {
    pub entries: Vec<TimelineEntry>,
    /// The `before` that gives the next page, if there may be one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<i64>,
}

/// Params of `deleted`: deleted documents, the latest deleted first. For whom
/// `timeline` is; an app without the `history` capability may ask for those of a type
/// it may change all of.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DeletedParams {
    /// Leave out this many of the latest: those already had.
    #[serde(default)]
    pub skip: u32,
    /// At most this many (default 50, at most 200).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// Only documents of this type.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub doc_type: Option<String>,
    /// Those system services deleted too, not only apps.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub system: bool,
}

/// A deleted document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DeletedDoc {
    pub id: String,
    #[serde(rename = "type")]
    pub doc_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// When it was deleted, in milliseconds since the Unix epoch.
    pub at: i64,
    /// The app or service that deleted it.
    pub origin: String,
    /// The change set that did, which `put_back` takes to bring it back.
    pub change_set: i64,
}

/// Result of `deleted`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DeletedResult {
    pub docs: Vec<DeletedDoc>,
    /// Whether there are more after these.
    #[serde(default)]
    pub more: bool,
}

/// Params of `put_back`: make document `id` what it was just after change set
/// `change_set`, bringing it back if it's deleted. For whom `timeline` is; an
/// app without the `history` capability may for a document it may change, or that's
/// deleted and of a type it may change all of.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PutBackParams {
    pub id: String,
    pub change_set: i64,
}

/// Params of `undo_edits`: undo every edit to document `id` from change set `from`
/// to change set `to` (a stretch of typing, say) as one change set, keeping later
/// ones. They must all be one app's or service's. For whom `timeline` is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UndoEditsParams {
    pub id: String,
    pub from: i64,
    pub to: i64,
}

/// Params of `splice`: edit the text at field `path` (dotted, such as `body` or
/// `notes.summary`) of document `id`: at character `at`, delete `delete`
/// characters, then insert `insert`. The field becomes collaborative text (it reads
/// as a plain string everywhere), so concurrent edits merge and each splice is its
/// own change in history. Positions count Unicode characters, not bytes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SpliceParams {
    pub id: String,
    pub path: String,
    pub at: u32,
    #[serde(default)]
    pub delete: u32,
    #[serde(default)]
    pub insert: String,
}

/// A link out of a document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LinkInfo {
    /// The field holding the link, such as `from.contact` or `tracks.3`.
    pub path: String,
    /// The target's id.
    pub id: String,
    /// Whether the target exists (and isn't deleted).
    pub exists: bool,
}

/// A link into a document from another live document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BacklinkInfo {
    /// The linking document.
    pub id: String,
    #[serde(rename = "type")]
    pub doc_type: String,
    /// Its field holding the link.
    pub path: String,
}

/// Result of `links`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LinksResult {
    pub outgoing: Vec<LinkInfo>,
    pub incoming: Vec<BacklinkInfo>,
}

/// Params of `diff`: document `id` from just after change set `from` (0 for
/// before it was created) to just after change set `to`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DiffParams {
    pub id: String,
    pub from: i64,
    pub to: i64,
}

/// One field that differs. Objects are compared field by field, arrays and other
/// values as a whole.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FieldChangeInfo {
    pub path: String,
    /// Absent when the field didn't exist before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<Value>,
    /// Absent when the field doesn't exist after.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Value>,
}

/// Result of `diff`, sorted by path.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DiffResult {
    pub changes: Vec<FieldChangeInfo>,
}

/// Result of `schemas`: each system type's JSON Schema.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SchemasResult {
    pub schemas: std::collections::BTreeMap<String, Value>,
}

/// Result of `types`: every document type with live documents the caller may
/// read, and how many, by name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TypesResult {
    pub types: std::collections::BTreeMap<String, u64>,
}

/// Params of `usage`: one type, or every type with documents.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UsageParams {
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub doc_type: Option<String>,
}

/// How much one type's documents take.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TypeUsage {
    /// Live documents.
    pub count: u64,
    /// Their data and editing state: the JSON copy, the Loro snapshot and the
    /// updates not yet folded into it (not indexes or history).
    pub bytes: u64,
    /// The blobs they refer to, each counted once.
    pub blob_bytes: u64,
}

/// Result of `usage`. Needs the `storage` capability (or a system caller), as
/// `stats` does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UsageResult {
    pub types: std::collections::BTreeMap<String, TypeUsage>,
}

/// Result of `stats`: how much the database holds. Needs the `storage`
/// capability (or a system caller).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct StatsResult {
    /// The database file, with its write-ahead log.
    pub db_bytes: u64,
    pub docs: u64,
    pub types: u64,
    pub change_sets: u64,
    pub blobs: u64,
    pub blob_bytes: u64,
    /// This device, as backups name it: its database's peer id, in hex.
    #[serde(default)]
    pub device: String,
}

/// Result of `load`: how much dbd has done since it started. Two of them give rates
/// and how busy it was between them (sysmond does that, for `sysmon`'s samples).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LoadResult {
    /// How long dbd has served, in ms: what the times below are measured against.
    pub up_ms: f64,
    /// Requests answered that only read, the first results of live queries included.
    pub reads: u64,
    /// Requests answered that change something.
    pub writes: u64,
    /// How long the store's thread has worked, in ms. It does every write, live query
    /// and piece of upkeep, one at a time. What it's in the middle of counts so far.
    pub store_busy_ms: f64,
    /// How long the threads that only read have worked, in ms, added together.
    pub readers_busy_ms: f64,
    /// How many of those threads there are.
    pub readers: u32,
    /// Requests waiting their turn now.
    pub waiting: u32,
    /// Bytes dbd has had read from the disk and written to it, as the kernel counts
    /// them. Null where it doesn't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_read: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_written: Option<u64>,
}

/// A restore point: every document but mail as it was then, kept on the device.
/// dbd takes one an hour when anything changed, and keeps them all for a day, the
/// last of each day for a month and the last of each week for a year.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RestorePointInfo {
    /// When it was taken, in ms since the epoch: what names it.
    pub taken: i64,
    /// The newest change set it holds.
    pub change_set: i64,
    /// How many documents it holds.
    pub docs: u64,
}

/// Result of `restore_points`: newest first, and what they take on disk together.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RestorePointsResult {
    pub points: Vec<RestorePointInfo>,
    pub bytes: u64,
}

/// Result of `take_restore_point`: the new one, or none if nothing has changed
/// since the newest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TakeRestorePointResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken: Option<RestorePointInfo>,
}

/// Params of `go_back`: put documents back as they were in a restore point. For
/// system services and tools only. Documents made since stay, and so does mail.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GoBackParams {
    /// The restore point's `taken`.
    pub taken: i64,
    /// Only these documents, by id; all of the point's if absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docs: Option<Vec<String>>,
    /// The point is a backup's, in the file of this name in dbd's `points` directory,
    /// and the blobs it needs are in dbd's blob directory: backupd puts them there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// Delete the documents it doesn't hold, other than mail: for a backup of another
    /// device, whose settings and apps would otherwise be there twice.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replace: bool,
}

/// Result of `go_back`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GoBackResult {
    /// The change set that did it, which `undo` takes; none if everything was as it
    /// had been.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_set: Option<i64>,
    /// Documents whose data was put back.
    pub changed: u64,
    /// Deleted documents brought back, and ones this device never had.
    pub brought_back: u64,
    /// Documents deleted by `replace`.
    pub deleted: u64,
    /// Documents that were the same already.
    pub same: u64,
}

/// Params of `pin`: pin (or with `pinned` false, unpin) document `id`'s version
/// after change set `change_set`, so history compaction keeps it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PinParams {
    pub id: String,
    pub change_set: i64,
    #[serde(default = "yes")]
    pub pinned: bool,
}

fn yes() -> bool {
    true
}

/// Result of `compact`: what history compaction removed. Everything from the last
/// 30 days stays; older, the last version of each day, and after a year, of each
/// week. Then blobs nothing needs any more are deleted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CompactResult {
    /// Document versions removed from history.
    pub versions: u64,
    /// Change sets left with no versions, removed.
    pub change_sets: u64,
    pub blobs: u64,
    pub blob_bytes: u64,
}

/// Params of `trim`: which documents, and which of their top-level fields to
/// remove. It looks at up to `limit` documents of the type, in creation order
/// from just after `after`, and trims those matching `where`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TrimParams {
    #[serde(rename = "type")]
    pub doc_type: String,
    /// A filter as [`Query`] takes one; empty for every document of the type.
    #[serde(default, rename = "where", skip_serializing_if = "Map::is_empty")]
    pub filter: Map<String, Value>,
    /// Top-level fields to remove, leaving no trace in history.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unset: Vec<String>,
    /// The `next` of the call before, to go on from there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<i64>,
    /// How many documents to look at (default 100, at most 1,000). dbd answers
    /// nothing else while it trims them: on a Pi 4, a few seconds for 100 emails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// How many documents `trim` looks at when its params don't say.
pub const TRIM_BATCH: u32 = 100;

/// Result of `trim`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TrimResult {
    /// Documents of the type it looked at.
    pub looked_at: u64,
    /// Those it trimmed: they matched, and had history or fields to remove.
    pub trimmed: u64,
    /// The bytes the trimmed documents took before and take now (their state and
    /// JSON copy). The file keeps its size until `vacuum`.
    pub bytes_before: u64,
    pub bytes_after: u64,
    /// Where to go on from, as `after`; none when it has looked at them all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<i64>,
}

/// Result of `vacuum`: the database file's size, with its write-ahead log,
/// before and after.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct VacuumResult {
    pub bytes_before: u64,
    pub bytes_after: u64,
}

/// Params of `bodies`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BodiesParams {
    /// Keep them apart (true) or in the JSON copy (false) from now on. Left out, it
    /// only says how it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apart: Option<bool>,
}

/// Result of `bodies`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BodiesResult {
    /// Whether bodies are, or are being, kept apart from the JSON copy.
    pub apart: bool,
    /// While documents are being moved there: how many are still to be looked at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<u64>,
}

/// Params of `cache_blob`: keep blob `hash`, already stored, as a cached copy
/// for document `doc` until `expires` (ms since the epoch).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CacheBlobParams {
    pub hash: String,
    pub doc: String,
    pub expires: i64,
}

/// Result of `cache_usage` (the cached blobs) and `clear_cache` (those let go).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CacheUsageResult {
    pub blobs: u64,
    pub bytes: u64,
}

/// The most hashes one `missing_blobs` may ask about.
pub const MAX_MISSING_BLOBS: usize = 500;

/// Params of `missing_blobs`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MissingBlobsParams {
    pub hashes: Vec<String>,
}

/// Result of `missing_blobs`: those of the hashes asked about that aren't stored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MissingBlobsResult {
    pub missing: Vec<String>,
}

// --- Sync between devices (`docs/sync-protocol.md`): for backupd only. ---

/// The document types this device syncs: the result of `sync_types`, and the
/// params of `set_sync_types`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SyncTypes {
    pub types: Vec<String>,
}

/// One document's changes as sync carries them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SyncRecord {
    pub id: String,
    #[serde(rename = "type")]
    pub doc_type: String,
    /// When the document was made (ms).
    pub created: i64,
    /// When it was last changed (ms), if the device it's from said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated: Option<i64>,
    /// Loro updates (or a snapshot), hex.
    pub bytes: String,
}

/// The most raw record bytes `sync_outgoing` puts in one answer, and a
/// `sync_import` should carry: hex doubles them, and a bus frame holds 4 MB.
pub const SYNC_BATCH_BYTES: u64 = 1 << 20;

/// Params of `sync_outgoing`: at most `limit` documents, and about `max_bytes`
/// of them (one bigger document still comes alone).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SyncOutgoingParams {
    pub limit: u32,
    pub max_bytes: u64,
}

/// Result of `sync_outgoing`: synced documents changed since the last `sync_sent`,
/// and what `sync_sent` needs back once they're on their way.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SyncOutgoing {
    pub records: Vec<SyncRecord>,
    /// Each record's document's version (hex), in the same order.
    pub versions: Vec<String>,
    /// Where in the database's changes this looked from.
    #[serde(default)]
    pub from: Option<i64>,
    /// How far through the database's changes this looked.
    pub through: i64,
}

/// Params of `sync_sent`: the `versions`, `from` and `through` of a `sync_outgoing`,
/// and its records' ids.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SyncSentParams {
    pub ids: Vec<String>,
    pub versions: Vec<String>,
    #[serde(default)]
    pub from: Option<i64>,
    pub through: i64,
}

/// Params of `sync_import`: records from other devices, each merged as a change
/// set by `origin`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SyncImportParams {
    pub records: Vec<SyncRecord>,
    pub origin: String,
}

/// Result of `sync_import`: of the records, how many changed something, how many
/// were already here, how many were of types this device doesn't sync (left
/// alone), and the ones that couldn't be merged, with why.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SyncImported {
    pub changed: u32,
    pub unchanged: u32,
    pub ignored: u32,
    pub skipped: Vec<SyncSkipped>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SyncSkipped {
    pub id: String,
    pub why: String,
}

/// Params of `get_blob` and `blob_info`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HashParams {
    /// The blob's SHA-256, lowercase hex.
    pub hash: String,
}

/// A stored blob.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BlobInfo {
    pub hash: String,
    pub size: u64,
    /// When it was first stored, in milliseconds since the Unix epoch.
    pub created: i64,
    /// How many fields of live documents refer to it.
    pub refs: u64,
}

/// Largest blob `put_blob` takes.
pub const MAX_BLOB_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Most documents one query returns; a larger `limit` is an error.
pub const MAX_QUERY_LIMIT: u32 = 10_000;
/// The `limit` a query gets when it names none.
pub const DEFAULT_QUERY_LIMIT: u32 = 100;

/// Most live queries (`watch`) the service keeps open at once, across every caller.
pub const MAX_WATCHES: usize = 4096;

/// A stored document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Doc {
    /// A UUIDv7, so ids sort by creation time.
    pub id: String,
    /// The document's type, such as `Email`.
    #[serde(rename = "type")]
    pub doc_type: String,
    /// When it was created, in milliseconds since the Unix epoch.
    pub created: i64,
    /// When it last changed, in milliseconds since the Unix epoch.
    pub updated: i64,
    pub data: Map<String, Value>,
}

/// A query: documents of one type that match a filter, in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Query {
    #[serde(rename = "type")]
    pub doc_type: String,
    /// Field paths mapped to a value to equal or an object of operators (`$eq`,
    /// `$ne`, `$gt`, `$gte`, `$lt`, `$lte`, `$in`, `$nin`, `$exists`, `$contains`),
    /// plus `$and`, `$or` and `$not`, and on the whole document `$id`,
    /// `$createdBy`, `$created`, `$updated`, `$linksTo` and `$linkedFrom`.
    /// Empty matches every document of the type.
    #[serde(default, rename = "where", skip_serializing_if = "Map::is_empty")]
    pub filter: Map<String, Value>,
    /// Sort keys, most significant first: field paths, or `$updated` and
    /// `$created` for when a document last changed and when it was made. Ties
    /// go by when they were created, in the last key's direction: newest first
    /// after a `desc` key, and oldest first after an `asc` one or with no keys.
    #[serde(default, rename = "orderBy", skip_serializing_if = "Vec::is_empty")]
    pub order_by: Vec<OrderBy>,
    /// At most this many documents (default 100, at most 10,000).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// Skip this many matching documents first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u32>,
    /// Only these top-level fields of each document's data (all when empty):
    /// a list of emails without their bodies, say, which keeps a large result
    /// within a bus message. A live query's parts carry only these fields too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<String>,
}

impl Query {
    /// Every document of `doc_type`, in creation order.
    pub fn all(doc_type: impl Into<String>) -> Query {
        Query {
            doc_type: doc_type.into(),
            filter: Map::new(),
            order_by: Vec::new(),
            limit: None,
            offset: None,
            fields: Vec::new(),
        }
    }
}

/// A sort key: a field path (or `$updated`, `$created`) and a direction,
/// written `["date", "desc"]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OrderBy(pub String, pub Direction);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Asc,
    Desc,
}

/// Whether `name` can be a document type: a letter, then letters, digits, `_` and
/// `.` (for namespaced types such as `org.example.Note`), at most 128 bytes.
pub fn valid_type(name: &str) -> bool {
    name.len() <= 128
        && name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn more_is_left_out_of_the_json_when_false() {
        let part = WatchEvent::Initial { docs: vec![], as_of: None, more: false };
        assert_eq!(serde_json::to_value(&part).unwrap(), json!({"kind": "initial", "docs": []}));
        let old: WatchEvent =
            serde_json::from_value(json!({"kind": "diff", "added": [], "changed": [], "removed": []}))
                .unwrap();
        assert!(matches!(old, WatchEvent::Diff { more: false, .. }));
    }

    #[test]
    fn the_plans_query_parses() {
        let q: Query = serde_json::from_value(json!({
            "type": "Email",
            "where": {"read": false, "labels": {"$contains": "INBOX"}},
            "orderBy": [["date", "desc"]],
            "limit": 50
        }))
        .unwrap();
        assert_eq!(q.doc_type, "Email");
        assert_eq!(q.order_by, [OrderBy("date".into(), Direction::Desc)]);
        assert_eq!(q.limit, Some(50));
        assert_eq!(serde_json::to_value(Query::all("Note")).unwrap(), json!({"type": "Note"}));
    }

    #[test]
    fn type_names() {
        for good in ["Email", "org.example.Note", "A_1"] {
            assert!(valid_type(good), "{good}");
        }
        for bad in ["", "1Email", "Em ail", "E'mail", "é", &"x".repeat(129)] {
            assert!(!valid_type(bad), "{bad}");
        }
    }
}
