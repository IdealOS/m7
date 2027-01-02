//! The `db` service: [`db::Store`] on the bus.
//!
//! The store is synchronous (SQLite), so it runs on its own thread; the bus side
//! sends it one job per request and answers when the job is done. Those are handled
//! one at a time, in the order they arrive. Requests that only read go to threads
//! with connections of their own instead ([`readers`]), and see every write sent
//! before them; an in-memory store has none, and handles reads in turn too.
//!
//! Live queries (`watch`) are streamed requests. The store's thread keeps them in
//! [`db::Watches`]; a write asks for a flush, which runs at once, or [`BATCH`] after the
//! last one if that's later, so while writes keep coming those in between are covered
//! by one re-run and one part per live query. A cancel
//! (which the broker also sends when the caller disconnects) stops it.
//!
//! Each change is recorded with its origin: the requester's app id or service
//! name, as the broker stamped it, so no client can write in another's name.
//!
//! Apps get only what they're allowed ([`db::access`]): what they created, and
//! what their grants cover. dbd follows the grant table permd publishes; when an
//! app's grants change, its live queries are re-run under the new ones at once.
//! A system service acting for an app (the compositor, for a text field bound in
//! the app's window) adds `"as": "<app id>"` to the params, and is then treated,
//! and recorded, as that app. Apps may not use `as`.
//!
//! dbd also takes a restore point an hour (none when nothing changed), on a thread of
//! its own so requests aren't held up ([`restore_points`]). Blobs are read from the descriptor a `put_blob`
//! request carries off the store's thread, so a slow sender can't hold up other
//! requests; only recording the finished blob waits its turn.

use bus_client::{Client, Incoming};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use db::access::Scope;
use db::find::Bounds;
use db::{Blobs, Error, Store, Watches};
use protocol::BusError;
use protocol::bus::{MAX_FRAME_BYTES, Sender, code as bus_code, valid_app_id};
use protocol::db::{
    AtParams, AtResult, BacklinkInfo, BlobInfo, BodiesParams, BodiesResult, CacheBlobParams,
    CacheUsageResult, ChangeKind, ChangeSetInfo, ChangesParams, ChangesResult, CompactResult,
    CreateAllParams, CreateParams, DEFAULT_QUERY_LIMIT, DeletedParams, DiffParams, DiffResult, DocsResult,
    EraseParams, EraseResult, FieldChangeInfo, FindParams, FindResult, GoBackParams, GoBackResult,
    HashParams, HistoryResult, IdParams, LinkInfo, LinksResult, MAX_BLOB_BYTES, MAX_CREATE, MAX_ERASE,
    MAX_MISSING_BLOBS, MAX_WATCHES, MissingBlobsParams, MissingBlobsResult, PinParams, PutBackParams, Query,
    RestorePointInfo, RestorePointsResult, SYNC_BATCH_BYTES, SchemasResult, SearchParams, SearchResult,
    SpliceParams, StatsResult, SyncImportParams, SyncImported, SyncOutgoing, SyncOutgoingParams, SyncRecord,
    SyncSentParams, SyncSkipped, SyncTypes, TRIM_BATCH, TakeRestorePointResult, TrimParams, TrimResult,
    TypesResult, UndoEditsParams, UndoParams, UndoResult, UpdateParams, UsageParams, UsageResult,
    VIEW_AS_METHODS, VacuumResult, VersionInfo, code, method,
};
use protocol::perm::{self, AppGrants, GrantsResult};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, mpsc, oneshot};

mod backgrounds;
mod disk;
mod load;
mod readers;
pub mod restore_points;
use bus_client::service::{error, parse, to_value};
use disk::now_ms;
use load::Load;
use readers::{Pool, Readers, Writes};
use restore_points::RestorePoints;

/// Who a change is recorded as coming from.
pub fn origin(from: Option<&Sender>) -> String {
    match from {
        Some(Sender::Service(name)) => name.clone(),
        Some(Sender::App { app, .. }) => app.clone(),
        Some(Sender::Conn(n)) => format!("conn {n}"),
        None => "unknown".into(),
    }
}

/// The latest grant table, by app.
pub type Grants = HashMap<String, AppGrants>;

/// Who a request is for, as far as access goes.
#[derive(Debug, Clone, PartialEq)]
pub enum Caller {
    /// A system service or tool, recorded under this origin. Anything goes.
    System(String),
    /// An app: only what it may.
    App(String),
    /// `by` (a system service or tool, or an app holding `inspect_data`)
    /// reading as `app` sees it: `app`'s scope, and only the methods in
    /// [`VIEW_AS_METHODS`] and `watch`.
    ViewAs { by: Box<Caller>, app: String },
}

/// Refuse unless `by` may read as other apps do (`view_as`).
fn may_view(by: &Caller, grants: &Grants) -> Result<(), BusError> {
    match by {
        Caller::System(_) => Ok(()),
        Caller::App(app) if scope(app, grants).has(perm::capability::INSPECT_DATA) => Ok(()),
        Caller::App(app) => Err(denied(format!("{app} needs the inspect_data capability for view_as"))),
        Caller::ViewAs { .. } => Err(denied("view_as can't be nested")),
    }
}

/// Who `params` from `from` is for. A system service acting for an app sends
/// `"as": "<app id>"`, and a reader looking as an app does `"view_as": "<app
/// id>"`; either is taken out of the params. Whether a reader may look is
/// decided later, with the grants ([`handle`]).
pub fn caller(from: Option<&Sender>, params: &mut Value) -> Result<Caller, BusError> {
    let on_behalf = params.as_object_mut().and_then(|p| p.remove("as"));
    let view_as = params.as_object_mut().and_then(|p| p.remove("view_as"));
    if let Some(view_as) = view_as {
        let Value::String(app) = view_as else {
            return Err(error(bus_code::BAD_REQUEST, "`view_as` takes an app id"));
        };
        if !valid_app_id(&app) {
            return Err(error(bus_code::BAD_REQUEST, "`view_as` takes an app id"));
        }
        if on_behalf.is_some() {
            return Err(error(bus_code::BAD_REQUEST, "`as` and `view_as` don't go together"));
        }
        let by = match from {
            Some(Sender::App { app, .. }) => Caller::App(app.clone()),
            from => Caller::System(origin(from)),
        };
        return Ok(Caller::ViewAs { by: Box::new(by), app });
    }
    match (from, on_behalf) {
        (Some(Sender::App { app, .. }), None) => Ok(Caller::App(app.clone())),
        (Some(Sender::App { .. }), Some(_)) => {
            Err(error(bus_code::PERMISSION_DENIED, "apps can't act for other apps (`as`)"))
        }
        (_, Some(Value::String(app))) if valid_app_id(&app) => Ok(Caller::App(app)),
        (_, Some(_)) => Err(error(bus_code::BAD_REQUEST, "`as` takes an app id")),
        (from, None) => Ok(Caller::System(origin(from))),
    }
}

/// Run one request for `caller` against the store.
pub fn handle(
    store: &mut Store,
    caller: &Caller,
    grants: &Grants,
    method: &str,
    params: Value,
) -> Result<Value, BusError> {
    match caller {
        Caller::System(origin) => handle_system(store, origin, method, params),
        Caller::App(app) => handle_app(store, &scope(app, grants), method, params),
        Caller::ViewAs { by, app } => {
            may_view(by, grants)?;
            if !VIEW_AS_METHODS.contains(&method) {
                return Err(error(
                    bus_code::BAD_REQUEST,
                    format!("{method} doesn't take view_as: it only reads"),
                ));
            }
            handle_app(store, &scope(app, grants), method, params)
        }
    }
}

fn scope(app: &str, grants: &Grants) -> Scope {
    Scope::new(app, grants.get(app).cloned().unwrap_or_default())
}

fn denied(why: impl Into<String>) -> BusError {
    error(bus_code::PERMISSION_DENIED, why)
}

/// Refuse unless the app may read (or, with `write`, change) live document `id`.
fn check(store: &Store, scope: &Scope, id: &str, write: bool) -> Result<(), BusError> {
    let doc_type = store.type_of(id).map_err(err)?;
    let filter = if write { scope.write(&doc_type) } else { scope.read(&doc_type) };
    if store.matches(id, &filter).map_err(err)? {
        Ok(())
    } else {
        let verb = if write { "change" } else { "read" };
        Err(denied(format!("{} may not {verb} {doc_type} {id}", scope.app)))
    }
}

/// Refuse unless the app may `verb` (erase, bring back) document `id`: one it may delete,
/// or of those already deleted, one it made or of a type it may change all of (a grant's
/// filter can't be tried on a deleted document's data).
fn check_any(store: &Store, scope: &Scope, id: &str, verb: &str) -> Result<(), BusError> {
    let (doc_type, live) = store.type_of_any(id).map_err(err)?;
    if live {
        return check(store, scope, id, true);
    }
    let own = store.creator(id).map_err(err)?.is_some_and(|by| scope.made_by(&by));
    if own || scope.write(&doc_type).is_empty() {
        Ok(())
    } else {
        Err(denied(format!("{} may not {verb} {doc_type} {id}", scope.app)))
    }
}

/// Refuse unless some document the app may read refers to blob `hash`.
fn check_blob(store: &Store, scope: &Scope, hash: &str) -> Result<(), BusError> {
    for id in store.blob_docs(hash).map_err(err)? {
        if check(store, scope, &id, false).is_ok() {
            return Ok(());
        }
    }
    // A cached copy, for a document it may read.
    for id in store.cache_docs(hash).map_err(err)? {
        if check(store, scope, &id, false).is_ok() {
            return Ok(());
        }
    }
    store.blob_info(hash).map_err(err)?; // a missing blob is not_found
    Err(denied(format!("{} may not read blob {hash}", scope.app)))
}

/// What an app with the `history` capability may do with every document.
const HISTORY_METHODS: &[&str] = &[
    method::HISTORY,
    method::AT,
    method::DIFF,
    method::PIN,
    method::CHANGES,
    method::UNDO,
    method::TIMELINE,
    method::DELETED,
    method::PUT_BACK,
    method::UNDO_EDITS,
];

/// A request from an app, limited to its scope.
fn handle_app(store: &mut Store, scope: &Scope, method: &str, params: Value) -> Result<Value, BusError> {
    let app = scope.app.as_str();
    if HISTORY_METHODS.contains(&method) && scope.has(perm::capability::HISTORY) {
        return handle_system(store, app, method, params);
    }
    match method {
        method::CREATE => {
            let p: CreateParams = parse(params)?;
            let Some(filter) = scope.create(&p.doc_type) else {
                return Err(denied(format!("{app} may not create {} documents", p.doc_type)));
            };
            reply(store.guarded(filter, |s| s.create_in(&p.doc_type, &p.data, app, p.change_set)))
        }
        method::UPDATE => {
            let p: UpdateParams = parse(params)?;
            check(store, scope, &p.id, true)?;
            let filter = scope.write(&store.get(&p.id).map_err(err)?.doc_type);
            reply(store.guarded(filter, |s| s.update_in(&p.id, &p.patch, app, p.change_set)))
        }
        method::SPLICE => {
            let p: SpliceParams = parse(params)?;
            check(store, scope, &p.id, true)?;
            let filter = scope.write(&store.get(&p.id).map_err(err)?.doc_type);
            let set = store.guarded(filter, |s| {
                s.splice(&p.id, &p.path, p.at as usize, p.delete as usize, &p.insert, app)
            });
            reply(set.map(|change_set| UndoResult { change_set }))
        }
        method::DELETE => {
            let id = parse::<IdParams>(params)?.id;
            check(store, scope, &id, true)?;
            reply(store.delete(&id, app).map(|change_set| UndoResult { change_set }))
        }
        method::PIN => {
            // Keeping a version is a change to the document's history.
            let id = parse::<PinParams>(params.clone())?.id;
            check(store, scope, &id, true)?;
            handle_system(store, app, method, params)
        }
        method::GET | method::HISTORY | method::AT | method::DIFF => {
            let id = params.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
            // What a deleted one held, to an app that may bring it back.
            let deleted = method == method::AT && !store.type_of_any(&id).map_err(err)?.1;
            if deleted {
                check_any(store, scope, &id, "read")?;
            } else {
                check(store, scope, &id, false)?;
            }
            handle_system(store, app, method, params)
        }
        method::SQL => {
            // A view of a type it may read all of: its rows aren't filtered.
            let allowed: Vec<&str> =
                db::sql::VIEWS.iter().filter(|v| scope.read(v.1).is_empty()).map(|v| v.0).collect();
            run_sql(store, params, &allowed)
        }
        method::LINKS => {
            let id = parse::<IdParams>(params.clone())?.id;
            check(store, scope, &id, false)?;
            let mut links: LinksResult = from_value(handle_system(store, app, method, params)?);
            links.incoming.retain(|b| check(store, scope, &b.id, false).is_ok());
            Ok(to_value(links))
        }
        method::CHANGES => {
            // Only the app's own.
            let mut sets: ChangesResult = from_value(handle_system(store, app, method, params)?);
            sets.change_sets.retain(|c| scope.made_by(&c.origin));
            Ok(to_value(sets))
        }
        method::UNDO => {
            let p: UndoParams = parse(params.clone())?;
            let set = store.change_set(p.change_set).map_err(err)?;
            if !scope.made_by(&set.origin) {
                return Err(denied(format!("{app} may undo only its own changes")));
            }
            for id in &set.docs {
                let own = store.creator(id).map_err(err)?.is_some_and(|by| scope.made_by(&by));
                // What it deleted is gone by now, whoever made it.
                if !own && check_any(store, scope, id, "bring back").is_err() {
                    return Err(denied(format!("{app} may no longer change {id}")));
                }
            }
            handle_system(store, app, method, params)
        }
        method::BLOB_INFO => {
            let hash = parse::<HashParams>(params.clone())?.hash;
            check_blob(store, scope, &hash)?;
            handle_system(store, app, method, params)
        }
        method::SCHEMAS => handle_system(store, app, method, params),
        method::SYNC_TYPES => {
            // Of the types it reads all of, those whose deletes reach other devices.
            let mut types = store.sync_types().map_err(err)?;
            types.retain(|t| scope.read(t).is_empty());
            Ok(to_value(SyncTypes { types }))
        }
        method::TYPES => {
            // Only types it can read some of, counting only those it can.
            let mut types = std::collections::BTreeMap::new();
            for t in store.types().map_err(err)?.into_keys() {
                let n = store.count(&scope.query(&Query::all(t.clone()))).map_err(err)?;
                if n > 0 {
                    types.insert(t, n);
                }
            }
            Ok(to_value(TypesResult { types }))
        }
        method::RESTORE_POINTS | method::TAKE_RESTORE_POINT | method::STATS | method::USAGE => {
            Err(denied(format!("{app} needs the storage capability for {method}")))
        }
        method::DELETED => {
            // Of a type it may change all of, as for erasing them.
            let p: DeletedParams = parse(params.clone())?;
            match &p.doc_type {
                Some(t) if scope.write(t).is_empty() => handle_system(store, app, method, params),
                Some(t) => Err(denied(format!("{app} may not see deleted {t} documents"))),
                None => Err(denied(format!("{app} needs the history capability for every type's {method}"))),
            }
        }
        method::PUT_BACK => {
            let p: PutBackParams = parse(params)?;
            check_any(store, scope, &p.id, "bring back")?;
            let filter = scope.write(&store.type_of_any(&p.id).map_err(err)?.0);
            let set = store.guarded(filter, |s| s.put_back(&p.id, p.change_set, app));
            reply(set.map(|change_set| UndoResult { change_set }))
        }
        method::TIMELINE | method::UNDO_EDITS => {
            Err(denied(format!("{app} needs the history capability for {method}")))
        }
        method::GO_BACK
        | method::TRIM
        | method::VACUUM
        | method::BODIES
        | method::SET_SYNC_TYPES
        | method::SYNC_OUTGOING
        | method::SYNC_SENT
        | method::SYNC_IMPORT
        | method::LOAD
        | method::CREATE_ALL => Err(denied(format!("only system services may {method}"))),
        other => Err(error(bus_code::BAD_REQUEST, format!("db has no method {other:?}"))),
    }
}

/// What `caller` may read: only some of it, for an app.
fn reads(caller: &Caller, grants: &Grants) -> Result<Option<Scope>, BusError> {
    match caller {
        Caller::System(_) => Ok(None),
        Caller::App(app) => Ok(Some(scope(app, grants))),
        Caller::ViewAs { by, app } => may_view(by, grants).map(|()| Some(scope(app, grants))),
    }
}

/// `q` as `caller` may run it: an app's finds only what it may read.
fn scoped(caller: &Caller, grants: &Grants, q: &Query) -> Result<Query, BusError> {
    Ok(reads(caller, grants)?.map_or_else(|| q.clone(), |s| s.query(q)))
}

/// `query`, `search` or `find`, whose answers can hold many documents: as JSON of at
/// most a bus message. Reading stops once it's more than that, which can't be sent.
fn read_many(
    store: &Store,
    caller: &Caller,
    grants: &Grants,
    method: &str,
    params: Value,
) -> Result<String, BusError> {
    let most = MAX_FRAME_BYTES as usize;
    if method == method::QUERY {
        let q = scoped(caller, grants, &parse(params)?)?;
        return store.query_json(&q, most).map_err(err);
    }
    // Found, then filtered, so an app may get fewer than `limit`.
    let scope = reads(caller, grants)?;
    let allowed = |id: &str| scope.as_ref().is_none_or(|s| check(store, s, id, false).is_ok());
    let bounds = Bounds { allowed: &allowed, most };
    let json = if method == method::SEARCH {
        let p: SearchParams = parse(params)?;
        let limit = p.limit.unwrap_or(DEFAULT_QUERY_LIMIT);
        let docs = store.search_within(&p.text, p.doc_type.as_deref(), limit, &p.fields, bounds);
        serde_json::to_string(&SearchResult { docs: docs.map_err(err)? })
    } else {
        let hits = store.find_within(&parse::<FindParams>(params)?, bounds).map_err(err)?;
        serde_json::to_string(&FindResult { hits })
    };
    Ok(json.expect("db results serialize"))
}

fn from_value<T: DeserializeOwned>(v: Value) -> T {
    serde_json::from_value(v).expect("db results parse")
}

/// A store error as the bus error it's answered with.
fn err(e: Error) -> BusError {
    reply::<()>(Err(e)).expect_err("an error")
}

/// `sql` over the views in `allowed`.
fn run_sql(store: &mut Store, params: Value, allowed: &[&str]) -> Result<Value, BusError> {
    let p: protocol::db::SqlParams = parse(params)?;
    let limit = p.limit.unwrap_or(protocol::db::DEFAULT_SQL_ROWS).clamp(1, protocol::db::MAX_SQL_ROWS);
    reply(store.sql(&p.sql, allowed, limit as usize))
}

/// Run one request against the store, unrestricted, recorded as `origin`.
fn handle_system(store: &mut Store, origin: &str, method: &str, params: Value) -> Result<Value, BusError> {
    match method {
        method::CREATE => {
            let p: CreateParams = parse(params)?;
            reply(store.create_in(&p.doc_type, &p.data, origin, p.change_set))
        }
        method::CREATE_ALL => {
            let p: CreateAllParams = parse(params)?;
            if p.docs.len() > MAX_CREATE {
                return Err(error(bus_code::BAD_REQUEST, format!("at most {MAX_CREATE} documents at once")));
            }
            reply(store.create_all(&p.doc_type, &p.docs, origin).map(|docs| DocsResult { docs }))
        }
        method::GET => reply(store.get(&parse::<IdParams>(params)?.id)),
        method::SQL => {
            let all: Vec<&str> = db::sql::VIEWS.iter().map(|v| v.0).collect();
            run_sql(store, params, &all)
        }
        method::UPDATE => {
            let p: UpdateParams = parse(params)?;
            reply(store.update_in(&p.id, &p.patch, origin, p.change_set))
        }
        method::DELETE => {
            let set = store.delete(&parse::<IdParams>(params)?.id, origin);
            reply(set.map(|change_set| UndoResult { change_set }))
        }
        method::HISTORY => {
            let versions = store.history(&parse::<IdParams>(params)?.id).map(|versions| HistoryResult {
                versions: versions
                    .into_iter()
                    .map(|v| VersionInfo {
                        change_set: v.change_set,
                        at: v.at,
                        origin: v.origin,
                        kind: kind(v.kind),
                        undoes: v.undoes,
                        undone: v.undone,
                        pinned: v.pinned,
                    })
                    .collect(),
            });
            reply(versions)
        }
        method::AT => {
            let p: AtParams = parse(params)?;
            reply(store.at(&p.id, p.change_set).map(|data| AtResult { data }))
        }
        method::CHANGES => {
            let p: ChangesParams = parse(if params.is_null() { serde_json::json!({}) } else { params })?;
            let sets = store.change_sets(p.limit.unwrap_or(DEFAULT_QUERY_LIMIT)).map(|sets| ChangesResult {
                change_sets: sets
                    .into_iter()
                    .map(|c| ChangeSetInfo {
                        id: c.id,
                        at: c.at,
                        origin: c.origin,
                        undoes: c.undoes,
                        docs: c.docs,
                    })
                    .collect(),
            });
            reply(sets)
        }
        method::UNDO => {
            let p: UndoParams = parse(params)?;
            reply(store.undo(p.change_set, origin).map(|change_set| UndoResult { change_set }))
        }
        method::TIMELINE => reply(store.timeline(&parse(params)?)),
        method::DELETED => reply(store.deleted(&parse(params)?)),
        method::PUT_BACK => {
            let p: PutBackParams = parse(params)?;
            let set = store.put_back(&p.id, p.change_set, origin);
            reply(set.map(|change_set| UndoResult { change_set }))
        }
        method::UNDO_EDITS => {
            let p: UndoEditsParams = parse(params)?;
            let set = store.undo_edits(&p.id, p.from, p.to, origin);
            reply(set.map(|change_set| UndoResult { change_set }))
        }
        method::LINKS => reply(store.links(&parse::<IdParams>(params)?.id).map(|(out, back)| {
            LinksResult {
                outgoing: out
                    .into_iter()
                    .map(|l| LinkInfo { path: l.path, id: l.id, exists: l.exists })
                    .collect(),
                incoming: back
                    .into_iter()
                    .map(|b| BacklinkInfo { id: b.id, doc_type: b.doc_type, path: b.path })
                    .collect(),
            }
        })),
        method::DIFF => {
            let p: DiffParams = parse(params)?;
            reply(store.diff(&p.id, p.from, p.to).map(|changes| {
                DiffResult {
                    changes: changes
                        .into_iter()
                        .map(|c| FieldChangeInfo { path: c.path, before: c.before, after: c.after })
                        .collect(),
                }
            }))
        }
        method::TYPES => reply(store.types().map(|types| TypesResult { types })),
        method::SCHEMAS => reply(Ok(SchemasResult {
            schemas: db::schemas::all().iter().map(|(name, s)| (name.clone(), s.json.clone())).collect(),
        })),
        method::BLOB_INFO => reply(store.blob_info(&parse::<HashParams>(params)?.hash).map(blob_info)),
        method::SPLICE => {
            let p: SpliceParams = parse(params)?;
            let set = store.splice(&p.id, &p.path, p.at as usize, p.delete as usize, &p.insert, origin);
            reply(set.map(|change_set| UndoResult { change_set }))
        }
        method::PIN => {
            let p: PinParams = parse(params)?;
            reply(store.pin(&p.id, p.change_set, p.pinned))
        }
        other => Err(error(bus_code::BAD_REQUEST, format!("db has no method {other:?}"))),
    }
}

fn kind(k: db::Kind) -> ChangeKind {
    match k {
        db::Kind::Create => ChangeKind::Create,
        db::Kind::Update => ChangeKind::Update,
        db::Kind::Delete => ChangeKind::Delete,
        db::Kind::Restore => ChangeKind::Restore,
    }
}

fn blob_info(b: db::BlobInfo) -> BlobInfo {
    BlobInfo { hash: b.hash, size: b.size, created: b.created, refs: b.refs }
}

fn point_info(p: db::PointInfo) -> RestorePointInfo {
    RestorePointInfo { taken: p.taken, change_set: p.change_set, docs: p.docs }
}

fn reply<T: Serialize>(result: db::Result<T>) -> Result<Value, BusError> {
    match result {
        Ok(v) => Ok(serde_json::to_value(v).expect("db results serialize")),
        Err(e @ Error::NotFound(_)) => Err(error(code::NOT_FOUND, e.to_string())),
        Err(Error::Denied(why)) => Err(denied(why)),
        Err(Error::Invalid(why)) => Err(error(bus_code::BAD_REQUEST, why)),
        Err(e @ Error::TooBig { .. }) => Err(error(bus_code::LIMIT_EXCEEDED, e.to_string())),
        Err(e @ Error::Busy) => Err(error(code::BUSY, e.to_string())),
        Err(e) => {
            log::error!("dbd: {e}");
            Err(error(code::INTERNAL, e.to_string()))
        }
    }
}

/// The least time from one re-run of the live queries to the next, so a burst of
/// writes becomes a few parts per live query rather than one per write. A write with
/// none that shortly before it is shown at once.
pub const BATCH: Duration = Duration::from_millis(16);

/// How often dbd compacts history, and how long after starting it first does, so
/// it isn't part of booting.
pub const COMPACT_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
pub const COMPACT_FIRST: Duration = Duration::from_secs(10 * 60);

/// How long deleted mail can be brought back. Then dbd erases it, just before the
/// daily compaction: Gmail has it, and maild deletes a lot by itself.
pub const KEEP_DELETED_MAIL: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The types dbd erases for good a week after they're deleted ([`KEEP_DELETED_MAIL`]):
/// mail, and chat and clipboard history, whose deleted items mustn't stay readable in
/// their history.
pub const ERASED_WHEN_DELETED: [&str; protocol::mail::TYPES.len() + protocol::chat::TYPES.len() + 1] = {
    let (m, c) = (protocol::mail::TYPES, protocol::chat::TYPES);
    [m[0], m[1], m[2], m[3], c[0], c[1], c[2], protocol::scene::CLIP_TYPE]
};
/// How long after failing to take erased documents out of restore points it's tried again.
const ERASE_AGAIN: Duration = Duration::from_secs(10 * 60);
/// How many deleted documents are erased at a time, and the pause between batches,
/// so requests get the store's thread in between. Erasing an email reads all its
/// pages, about 40 KB on average, and a Pi reads its SD card at about 12 MB/s.
pub const PURGE_BATCH: u32 = 25;
pub const PURGE_PAUSE: Duration = Duration::from_millis(50);

/// How long after starting dbd begins giving documents title rows for `find`,
/// after the migration that adds them, so it isn't part of booting; and the
/// pause between batches, so requests get the store's thread in between.
pub const FILL_TITLES_FIRST: Duration = Duration::from_secs(20);
pub const FILL_TITLES_PAUSE: Duration = Duration::from_millis(10);

/// How often query statistics are refreshed, and how long after starting first.
const OPTIMIZE_EVERY: Duration = Duration::from_secs(60 * 60);
const OPTIMIZE_FIRST: Duration = Duration::from_secs(10 * 60);

/// Free space `vacuum` leaves on the disk beyond its copy, in bytes.
pub const VACUUM_MARGIN: u64 = 64 << 20;

/// How long after starting dbd goes on moving documents' bodies, if it was (see
/// [`db::bodies`]).
const MOVE_BODIES_FIRST: Duration = Duration::from_secs(20);

/// Pages given back at a time to the file system after the daily compaction, and
/// the pause between.
const RELEASE_PAGES: u32 = 256;
const RELEASE_PAUSE: Duration = Duration::from_millis(250);

/// Where dbd keeps the files beside its database.
#[derive(Debug, Clone)]
pub struct Config {
    /// Restore points (see [`restore_points`]); none takes none.
    pub points: Option<PathBuf>,
    pub blobs: PathBuf,
}

impl Config {
    /// `points/` and `blobs/` next to the database at `db`.
    pub fn beside(db: &std::path::Path) -> Config {
        let dir = db.parent().unwrap_or(std::path::Path::new("."));
        Config { points: Some(dir.join("points")), blobs: dir.join("blobs") }
    }
}

/// The result of a request.
enum Answer {
    Value(Value),
    /// JSON text, for one that can be big: parsed it takes some 20 times the memory.
    Json(String),
}

type Reply = oneshot::Sender<Result<Answer, BusError>>;

/// Work for the store's thread.
enum Job {
    /// An ordinary request.
    Call { caller: Caller, method: String, params: Value, reply: Reply },
    /// Start a live query for streamed request `id`.
    Watch { id: u64, caller: Caller, params: Value },
    /// permd published a new grant table.
    Grants(Grants),
    /// The request `id` was cancelled (or its caller went away): stop its live
    /// query, if it has one.
    Unwatch { id: u64 },
    /// Re-run the live queries that changes since the last flush could affect, and
    /// say when that's done.
    Flush(oneshot::Sender<()>),
    /// Refresh query statistics.
    Check,
    /// Erase a batch of mail deleted more than [`KEEP_DELETED_MAIL`] ago, from just
    /// after cursor `after`.
    Purge { after: i64, done: oneshot::Sender<db::Result<db::Purged>> },
    /// Thin the history of the next batch of documents after row `after`.
    Thin { after: i64, done: oneshot::Sender<db::Result<db::Thinned>> },
    /// The daily history compaction.
    Compact,
    /// Record a blob whose file was just written.
    AddBlob { hash: String, size: u64, reply: Reply },
    /// Look up a blob and open it, to answer `get_blob`.
    GetBlob { hash: String, caller: Caller, reply: oneshot::Sender<Result<(Value, OwnedFd), BusError>> },
    /// The builder is starting (true) or has finished (false) building an index.
    BuildingIndex(bool),
    /// A missing schema index has been built on the builder's connection.
    IndexBuilt(db::schemas::Index),
    /// Give a batch of documents title rows for `find`; answered with whether
    /// there are more.
    FillTitles(oneshot::Sender<bool>),
    /// Move a few documents' bodies to where they're to be kept, answered with
    /// whether there are more.
    MoveBodies(oneshot::Sender<bool>),
    /// Give some free pages back, answered with whether there are more.
    ReleasePages(oneshot::Sender<bool>),
    /// Delete the files of erased documents, which restore points have let go of.
    FinishErasing { leaving: db::Leaving, forgotten: db::Forgotten, done: oneshot::Sender<bool> },
}

/// The way to the store's thread, counting the writes that go there for the reads
/// that come after them.
#[derive(Clone)]
struct Jobs {
    queue: mpsc::Sender<(Instant, Job)>,
    writes: Arc<Writes>,
}

impl Jobs {
    async fn send(&self, job: Job) -> Result<(), Gone> {
        self.count(&job);
        self.queue.send((Instant::now(), job)).await.map_err(|_| Gone)
    }

    fn blocking_send(&self, job: Job) -> Result<(), Gone> {
        self.count(&job);
        self.queue.blocking_send((Instant::now(), job)).map_err(|_| Gone)
    }

    /// How many jobs are waiting their turn.
    fn waiting(&self) -> usize {
        self.queue.max_capacity() - self.queue.capacity()
    }

    fn count(&self, job: &Job) {
        if readers::is_write(job) {
            self.writes.sent();
        }
    }

    fn downgrade(&self) -> WeakJobs {
        WeakJobs { queue: self.queue.downgrade(), writes: self.writes.clone() }
    }
}

/// [`Jobs`] that don't keep the store's thread running.
#[derive(Clone)]
struct WeakJobs {
    queue: mpsc::WeakSender<(Instant, Job)>,
    writes: Arc<Writes>,
}

impl WeakJobs {
    fn upgrade(&self) -> Option<Jobs> {
        self.queue.upgrade().map(|queue| Jobs { queue, writes: self.writes.clone() })
    }
}

/// The store's thread has ended.
struct Gone;

/// Run `flush` whenever a write has asked for one, until it fails: at once, or
/// [`BATCH`] after the last one was done if that's later. From when it was done, not
/// asked for: one can take longer than that, and writes that keep coming would then
/// each have their own.
///
/// Every write is covered. It asks once it's made, and one asking while a flush is
/// queued or running leaves a permit in `asked` for another.
async fn flush_after_writes<F>(asked: &Notify, mut flush: impl FnMut() -> F)
where
    F: Future<Output = Result<(), Gone>>,
{
    let mut next = tokio::time::Instant::now();
    loop {
        asked.notified().await;
        tokio::time::sleep_until(next).await;
        // The flush covers the writes that asked while this waited, too.
        let mut more = std::pin::pin!(asked.notified());
        if more.as_mut().enable() {
            // At once. Only dropped, it would give the permit back.
            more.await;
        }
        if flush().await.is_err() {
            return;
        }
        next = tokio::time::Instant::now() + BATCH;
    }
}

/// What the store's thread sends back for a live query.
enum Part {
    /// One part of its streamed answer, as JSON, and its room among those waiting.
    Frame(String, OwnedSemaphorePermit),
    /// The live query ended with this error.
    End(BusError),
}

/// Serve `store` on `bus`, which must already have claimed the `db` name, until
/// the connection closes. Fails only if the blob directory can't be made.
pub async fn serve(bus: Client, mut store: Store, config: Config) -> Result<(), String> {
    // Without it SQLite checkpoints inside commits, as slow as that can be.
    if let Err(e) = store.checkpoint_in_background(db::checkpoint::Limits::default()) {
        log::error!("dbd: no background checkpoints: {e}");
    }
    // Damaged restore points mustn't keep the database from being served.
    let db_file = store.connection().path().filter(|p| !p.is_empty()).map(PathBuf::from);
    let points = db_file.clone().zip(config.points.as_ref()).and_then(|(db, dir)| {
        RestorePoints::open(dir, db)
            .map(Arc::new)
            .inspect_err(|e| log::error!("dbd: no restore points: {e}"))
            .ok()
    });
    let blobs = Arc::new(Blobs::new(&config.blobs).map_err(|e| e.to_string())?);
    let missing = store.missing_indexes().to_vec();
    // Without one, queries go on without the missing indexes until the next start.
    let builder = if missing.is_empty() {
        None
    } else {
        store.index_builder().unwrap_or_else(|e| {
            log::error!("dbd: cannot open a connection to build indexes: {e}");
            None
        })
    };
    let store_titles_to_fill = store.titles_to_fill().unwrap_or_else(|e| {
        log::error!("dbd: checking for documents without titles: {e}");
        false
    });
    let moving_bodies = store.bodies_layout().map(|l| l.left.is_some()).unwrap_or_else(|e| {
        log::error!("dbd: checking where documents' bodies are: {e}");
        false
    });
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    let writes = Arc::new(Writes::default());
    let load = Arc::new(Load::default());
    let (queue_tx, queue) = mpsc::channel(256);
    let jobs = Jobs { queue: queue_tx, writes: writes.clone() };
    // Without them the store's thread reads too.
    let pool = db_file.and_then(|db| {
        Pool::start(db, blobs.clone(), writes.clone(), load.clone())
            .inspect_err(|e| log::error!("dbd: no connections for reads: {e}"))
            .ok()
    });
    let (parts_tx, mut parts) = mpsc::unbounded_channel::<(u64, Part)>();
    let parts_tx = Parts {
        queue: parts_tx,
        room: Arc::new(Semaphore::new(PARTS_WAITING)),
        pace: RefCell::new(Pace::new(Instant::now())),
        runtime: tokio::runtime::Handle::current(),
    };
    let flush = Arc::new(Notify::new());
    let bodies = Arc::new(Notify::new());
    let erasing = Arc::new(Notify::new());
    let worker = {
        let flush = flush.clone();
        let blobs = blobs.clone();
        let points = points.clone();
        let readers = pool.as_ref().map(|p| p.readers.clone());
        let bodies = bodies.clone();
        let erasing = erasing.clone();
        let load = load.clone();
        std::thread::spawn(move || {
            work(
                Worker { store, points, blobs, readers, bodies, erasing, thinned: 0 },
                queue,
                parts_tx,
                &flush,
                &writes,
                &load,
            );
            writes.end();
        })
    };

    // Indexes too slow to build before serving are built now, one at a time.
    if let Some(builder) = builder {
        let jobs = jobs.downgrade();
        std::thread::spawn(move || build_indexes(&builder, missing, &jobs));
    }

    // Documents from before `find` get their title rows, a batch at a time.
    if store_titles_to_fill {
        let weak_jobs = jobs.downgrade();
        tokio::spawn(async move {
            tokio::time::sleep(FILL_TITLES_FIRST).await;
            log::info!("dbd: giving documents title rows for find");
            let started = tokio::time::Instant::now();
            loop {
                let Some(jobs) = weak_jobs.upgrade() else { return };
                let (more, answer) = oneshot::channel();
                if jobs.send(Job::FillTitles(more)).await.is_err() {
                    return;
                }
                drop(jobs);
                match answer.await {
                    Ok(true) => tokio::time::sleep(FILL_TITLES_PAUSE).await,
                    Ok(false) => break,
                    Err(_) => return,
                }
            }
            log::info!("dbd: titles filled in in {:.1} s", started.elapsed().as_secs_f64());
        });
    }

    // Documents' bodies are moved when asked, a few at a time, with a pause as long
    // as each batch took: the rest of the store's work gets half its time.
    let weak_jobs = jobs.downgrade();
    tokio::spawn(async move {
        if moving_bodies {
            tokio::time::sleep(MOVE_BODIES_FIRST).await;
            bodies.notify_one();
        }
        loop {
            bodies.notified().await;
            let started = tokio::time::Instant::now();
            loop {
                let batch = tokio::time::Instant::now();
                match ask(&weak_jobs, Job::MoveBodies).await {
                    Ok(true) => tokio::time::sleep(batch.elapsed()).await,
                    Ok(false) => break,
                    Err(Gone) => return,
                }
            }
            log::info!("dbd: moved documents' bodies in {:.0} s", started.elapsed().as_secs_f64());
        }
    });

    // What erased documents leave behind, starting with what a last run didn't get to.
    if let Some(points) = points.clone() {
        erasing.notify_one();
        tokio::spawn(finish_erasing(points, erasing, jobs.downgrade()));
    }

    // Restore points. The task ends with the runtime or the store's thread.
    if let Some(points) = points {
        let weak_jobs = jobs.downgrade();
        tokio::spawn(async move {
            let mut every = tokio::time::interval_at(
                tokio::time::Instant::now() + restore_points::CHECK_EVERY,
                restore_points::CHECK_EVERY,
            );
            loop {
                every.tick().await;
                if weak_jobs.upgrade().is_none() {
                    break;
                }
                let points = points.clone();
                let _ = tokio::task::spawn_blocking(move || points.check()).await;
            }
        });
    }

    // Query statistics are refreshed hourly, first a while after starting.
    let weak_jobs = jobs.downgrade();
    tokio::spawn(async move {
        let first = tokio::time::Instant::now() + OPTIMIZE_FIRST;
        let mut every = tokio::time::interval_at(first, OPTIMIZE_EVERY);
        loop {
            every.tick().await;
            let Some(jobs) = weak_jobs.upgrade() else { break };
            if jobs.send(Job::Check).await.is_err() {
                break;
            }
        }
    });

    // The daily compaction, after erasing old deleted mail; first a while after
    // starting.
    let weak_jobs = jobs.downgrade();
    tokio::spawn(async move {
        let mut every = tokio::time::interval_at(tokio::time::Instant::now() + COMPACT_FIRST, COMPACT_EVERY);
        loop {
            every.tick().await;
            purge(&weak_jobs).await;
            thin(&weak_jobs).await;
            let Some(jobs) = weak_jobs.upgrade() else { break };
            if jobs.send(Job::Compact).await.is_err() {
                break;
            }
            drop(jobs);
            while let Ok(true) = ask(&weak_jobs, Job::ReleasePages).await {
                tokio::time::sleep(RELEASE_PAUSE).await;
            }
        }
    });

    // Holds only a weak sender, so it doesn't keep the store's thread running.
    let weak_jobs = jobs.downgrade();
    tokio::spawn(async move {
        flush_after_writes(&flush, || {
            let jobs = weak_jobs.upgrade();
            async {
                let (done, flushed) = oneshot::channel();
                jobs.ok_or(Gone)?.send(Job::Flush(done)).await?;
                flushed.await.map_err(|_| Gone)
            }
        })
        .await;
    });

    // It holds a connection handle, so it must end with serve (dropped or not),
    // or the connection (and the `db` name) would outlive it.
    let _grants = AbortOnDrop(tokio::spawn(follow_grants(bus.clone(), jobs.downgrade())));

    // Live query parts go out in the order the store's thread made them.
    let sender = bus.clone();
    let weak_jobs = jobs.downgrade();
    tokio::spawn(async move {
        while let Some((id, part)) = parts.recv().await {
            let sent = match part {
                Part::Frame(json, _room) => sender.stream_json(id, json).await,
                Part::End(e) => sender.respond(id, Err(e)).await,
            };
            if let Err(e) = sent {
                // Too big to send: end the live query with the reason.
                let _ =
                    sender.respond(id, Err(BusError { code: e.code().into(), message: e.to_string() })).await;
                // Not waited for: the store's thread may be waiting for room here.
                if let Some(jobs) = weak_jobs.upgrade() {
                    tokio::spawn(async move {
                        let _ = jobs.send(Job::Unwatch { id }).await;
                    });
                }
            }
        }
    });

    while let Some(incoming) = requests.next().await {
        // Who it's for, with any `as` taken out of the params.
        let incoming = match incoming {
            Incoming::Request { id, from, method, mut params, stream, fds } => {
                match caller(from.as_ref(), &mut params) {
                    Ok(who) => (Incoming::Request { id, from, method, params, stream, fds }, who),
                    Err(e) => {
                        let _ = bus.respond(id, Err(e)).await;
                        continue;
                    }
                }
            }
            cancel => (cancel, Caller::System(String::new())),
        };
        let job = match incoming {
            (Incoming::Request { id, method, params, stream: true, .. }, caller)
                if method == method::WATCH =>
            {
                Job::Watch { id, caller, params }
            }
            (Incoming::Request { id, method, .. }, _) if method == method::WATCH => {
                let e = error(bus_code::BAD_REQUEST, "watch must be sent as a streamed request");
                let _ = bus.respond(id, Err(e)).await;
                continue;
            }
            (Incoming::Request { id, method, fds, .. }, _) if method == method::PUT_BLOB => {
                tokio::spawn(put_blob(bus.clone(), jobs.clone(), blobs.clone(), id, fds));
                continue;
            }
            (Incoming::Request { id, method, params, .. }, caller) if method == method::GET_BLOB => {
                let hash = match parse::<HashParams>(params) {
                    Ok(p) => p.hash,
                    Err(e) => {
                        let _ = bus.respond(id, Err(e)).await;
                        continue;
                    }
                };
                let (reply, answer) = oneshot::channel();
                let bus = bus.clone();
                tokio::spawn(async move {
                    match answer.await {
                        Ok(Ok((info, fd))) => respond(&bus, id, Ok(info), vec![fd]).await,
                        Ok(Err(e)) => respond(&bus, id, Err(e), Vec::new()).await,
                        Err(_) => {}
                    }
                });
                Job::GetBlob { hash, caller, reply }
            }
            // Here and not in a queue, so it's answered while they're held up.
            (Incoming::Request { id, method, .. }, Caller::System(_)) if method == method::LOAD => {
                let waiting = jobs.waiting() + pool.as_ref().map_or(0, Pool::waiting);
                let _ = bus.respond(id, Ok(to_value(load.so_far(waiting)))).await;
                continue;
            }
            // As the daily compaction: old deleted mail goes first, then history is
            // thinned, both in batches.
            (Incoming::Request { id, method, params, .. }, caller @ Caller::System(_))
                if method == method::COMPACT =>
            {
                let reply = answer_later(&bus, id);
                let weak_jobs = jobs.downgrade();
                tokio::spawn(async move {
                    purge(&weak_jobs).await;
                    thin(&weak_jobs).await;
                    if let Some(jobs) = weak_jobs.upgrade() {
                        let _ = jobs.send(Job::Call { caller, method, params, reply }).await;
                    }
                });
                continue;
            }
            (Incoming::Request { id, method, params, .. }, caller) => {
                Job::Call { caller, method, params, reply: answer_later(&bus, id) }
            }
            // An ordinary request runs to the end, and the broker drops the answer
            // nobody wants; a live query stops.
            (Incoming::Cancel { id }, _) => Job::Unwatch { id },
        };
        let reads = match &job {
            Job::Call { method, .. } => readers::is_read(method),
            Job::GetBlob { .. } => true,
            _ => false,
        };
        match &pool {
            Some(pool) if reads => pool.send(job).await,
            _ if jobs.send(job).await.is_err() => break,
            _ => {}
        }
    }
    drop(jobs);
    let _ = tokio::task::spawn_blocking(move || {
        let _ = worker.join();
        if let Some(pool) = pool {
            pool.finish();
        }
    })
    .await;
    Ok(())
}

/// Whether `caller` may see storage stats and list and take restore points.
fn may_store(caller: &Caller, grants: &Grants) -> bool {
    match caller {
        Caller::System(_) => true,
        Caller::App(app) => scope(app, grants).has(perm::capability::STORAGE),
        Caller::ViewAs { .. } => false,
    }
}

fn cache_denied(method: &str) -> BusError {
    denied(format!("only Settings (with the storage capability) may {method}"))
}

/// Aborts a task when dropped.
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Pass permd's grant tables to the store's thread: the current one, then each
/// published change. Older tables than one already passed are skipped.
async fn follow_grants(bus: Client, jobs: WeakJobs) {
    let mut sub = match bus.subscribe(perm::GRANTS_TOPIC).await {
        Ok(s) => s,
        Err(e) => {
            log::error!("dbd: cannot follow grants ({e}); apps get only their own documents");
            return;
        }
    };
    let mut newest = -1;
    let mut pass = async |table: GrantsResult| {
        if table.version < newest {
            return true;
        }
        newest = table.version;
        let Some(jobs) = jobs.upgrade() else { return false };
        jobs.send(Job::Grants(perm::by_app(&table.grants))).await.is_ok()
    };
    // permd may have published before the subscription started.
    if let Ok(v) = bus.request(perm::SERVICE, perm::method::GRANTS, serde_json::json!({})).await
        && let Ok(table) = serde_json::from_value(v)
        && !pass(table).await
    {
        return;
    }
    while let Some(p) = sub.next().await {
        if p.from != Some(Sender::Service(perm::SERVICE.into())) {
            log::warn!("dbd: ignored grants published by {:?}", p.from);
            continue;
        }
        match serde_json::from_value::<GrantsResult>(p.data) {
            Ok(table) => {
                if !pass(table).await {
                    return;
                }
            }
            Err(e) => log::warn!("dbd: ignored a grant table it couldn't read: {e}"),
        }
    }
}

/// A channel whose answer is sent as request `id`'s response.
fn answer_later(bus: &Client, id: u64) -> Reply {
    let (reply, answer) = oneshot::channel();
    let bus = bus.clone();
    tokio::spawn(async move {
        match answer.await {
            Ok(Ok(Answer::Json(json))) => {
                if let Err(e) = bus.respond_json(id, json).await {
                    let why = BusError { code: e.code().into(), message: e.to_string() };
                    respond(&bus, id, Err(why), Vec::new()).await;
                }
            }
            Ok(Ok(Answer::Value(v))) => respond(&bus, id, Ok(v), Vec::new()).await,
            Ok(Err(e)) => respond(&bus, id, Err(e), Vec::new()).await,
            Err(_) => {}
        }
    });
    reply
}

/// Answer request `id`. If the answer can't be sent (most likely it's too big),
/// say so rather than leave the caller waiting for a timeout.
async fn respond(bus: &Client, id: u64, answer: Result<Value, BusError>, fds: Vec<OwnedFd>) {
    if let Err(e) = bus.respond_with(id, answer, fds).await {
        let _ = bus.respond(id, Err(BusError { code: e.code().into(), message: e.to_string() })).await;
    }
}

/// Store the file passed with `put_blob` request `id`, then record it.
async fn put_blob(bus: Client, jobs: Jobs, blobs: Arc<Blobs>, id: u64, fds: Vec<OwnedFd>) {
    let reply = answer_later(&bus, id);
    let mut fds = fds.into_iter();
    let (Some(fd), None) = (fds.next(), fds.next()) else {
        let _ = reply.send(Err(error(bus_code::BAD_REQUEST, "put_blob takes exactly one descriptor")));
        return;
    };
    let written = tokio::task::spawn_blocking(move || {
        let mut file = File::from(fd);
        // A pipe or socket could stall forever, so only regular files (memfds
        // included), whose end is known.
        match file.metadata() {
            Ok(m) if m.is_file() => {}
            Ok(_) => return Err(Error::Invalid("put_blob takes a regular file or memfd".into())),
            Err(e) => return Err(Error::Io(e.to_string())),
        }
        blobs.write(&mut file, MAX_BLOB_BYTES)
    })
    .await;
    match written {
        Ok(Ok((hash, size))) => {
            let _ = jobs.send(Job::AddBlob { hash, size, reply }).await;
        }
        Ok(Err(e)) => {
            let _ = reply.send(Err(err(e)));
        }
        Err(e) => {
            let _ = reply.send(Err(error(code::INTERNAL, format!("storing the blob: {e}"))));
        }
    }
}

/// Send the store's thread a job that says whether there's more of it to do.
async fn ask(jobs: &WeakJobs, job: impl FnOnce(oneshot::Sender<bool>) -> Job) -> Result<bool, Gone> {
    let (more, answer) = oneshot::channel();
    jobs.upgrade().ok_or(Gone)?.send(job(more)).await?;
    answer.await.map_err(|_| Gone)
}

/// What the store's thread owns, and each reader (without the restore points and
/// the readers).
struct Worker {
    store: Store,
    /// Restore points; none for an in-memory store, or if they couldn't be opened.
    points: Option<Arc<RestorePoints>>,
    blobs: Arc<Blobs>,
    /// The connections reads have; none if it does those itself.
    readers: Option<Arc<Readers>>,
    /// Told when documents' bodies are to be moved.
    bodies: Arc<Notify>,
    /// Told when documents were erased, to take them out of restore points.
    erasing: Arc<Notify>,
    /// Versions thinned out by [`Job::Thin`] since the last compaction's report.
    thinned: u64,
}

impl Worker {
    /// One of the methods that only read ([`readers::is_read`]).
    fn read(
        &mut self,
        caller: &Caller,
        grants: &Grants,
        method: &str,
        params: Value,
    ) -> Result<Answer, BusError> {
        if matches!(method, method::QUERY | method::SEARCH | method::FIND) {
            return read_many(&self.store, caller, grants, method, params).map(Answer::Json);
        }
        self.read_value(caller, grants, method, params).map(Answer::Value)
    }

    fn read_value(
        &mut self,
        caller: &Caller,
        grants: &Grants,
        method: &str,
        params: Value,
    ) -> Result<Value, BusError> {
        match method {
            method::STATS | method::USAGE if may_store(caller, grants) => self.storage_method(method, params),
            method::CACHE_USAGE if may_store(caller, grants) => {
                reply(self.store.cache_usage().map(|u| CacheUsageResult { blobs: u.blobs, bytes: u.bytes }))
            }
            method::CACHE_USAGE => Err(cache_denied(method)),
            method::MISSING_BLOBS => self.missing_blobs(params),
            _ => handle(&mut self.store, caller, grants, method, params),
        }
    }

    /// Have the readers plan their queries with the statistics just gathered.
    fn new_statistics(&self) {
        if let Some(r) = &self.readers {
            r.new_statistics();
        }
    }

    /// `stats` and `usage`.
    fn storage_method(&mut self, method: &str, params: Value) -> Result<Value, BusError> {
        match method {
            method::STATS => {
                let (docs, types, change_sets, blobs, blob_bytes) = self.store.counts().map_err(err)?;
                let db_bytes = self.store.file_bytes().map_err(err)?;
                Ok(to_value(StatsResult {
                    db_bytes,
                    docs,
                    types,
                    change_sets,
                    blobs,
                    blob_bytes,
                    device: format!("{:016x}", self.store.peer()),
                }))
            }
            _ => {
                let p: UsageParams = parse(params)?;
                reply(self.store.usage(p.doc_type.as_deref()).map(|types| UsageResult { types }))
            }
        }
    }

    /// Erase a batch of the mail deleted long enough ago, from just after cursor
    /// `after`.
    fn purge(&mut self, after: i64) -> db::Result<db::Purged> {
        let before = now_ms() - KEEP_DELETED_MAIL.as_millis() as i64;
        self.store.purge_deleted(&ERASED_WHEN_DELETED, before, after, PURGE_BATCH)
    }

    /// Thin the history of the next batch of documents after row `after` (see
    /// [`thin`]), counting what went for [`Worker::compact`] to report.
    fn thin(&mut self, after: i64) -> db::Result<db::Thinned> {
        let thinned = self.store.thin_versions(now_ms(), &db::Retention::default(), after, db::THIN_ROWS)?;
        self.thinned += thinned.versions;
        Ok(thinned)
    }

    /// The end of a compaction, after [`thin`] has thinned history: drop the change
    /// sets left with no versions and delete the blobs nothing needs, logging what
    /// went.
    fn compact(&mut self) -> db::Result<db::Compacted> {
        // Failing to read them fails the compaction, rather than lose a file they need.
        let held = match &self.points {
            Some(p) => p.points().held_blobs()?,
            None => HashSet::new(),
        };
        let referred = backgrounds::refer(&mut self.store)?;
        if referred > 0 {
            log::info!("dbd: the desktop background now keeps {referred} of its pictures");
        }
        let mut done =
            db::finish_compaction(&mut self.store, &self.blobs, now_ms(), &db::Retention::default(), &held)?;
        done.versions = std::mem::take(&mut self.thinned);
        if done != db::Compacted::default() {
            log::info!(
                "dbd: compacted history: {} versions, {} change sets, {} blobs ({} bytes)",
                done.versions,
                done.change_sets,
                done.blobs,
                done.blob_bytes
            );
        }
        Ok(done)
    }

    /// `erase`: documents and the files only they used, gone for good. Returns the
    /// answer and the documents that went, for live queries to drop.
    fn erase(
        &mut self,
        caller: &Caller,
        grants: &Grants,
        params: Value,
    ) -> Result<(Value, Vec<String>), BusError> {
        let p: EraseParams = parse(params)?;
        if p.ids.len() > MAX_ERASE {
            return Err(error(bus_code::BAD_REQUEST, format!("at most {MAX_ERASE} documents")));
        }
        let by = match caller {
            Caller::System(origin) => origin,
            Caller::App(app) => {
                let scope = scope(app, grants);
                p.ids.iter().try_for_each(|id| check_any(&self.store, &scope, id, "erase"))?;
                app
            }
            Caller::ViewAs { .. } => {
                return Err(error(bus_code::BAD_REQUEST, "erase doesn't take view_as: it only reads"));
            }
        };
        // A PDF's words go with it. The app needn't be able to erase those itself.
        let ids = self.store.with_pages(&p.ids).map_err(err)?;
        let how = db::Erase { dry_run: p.dry_run, everywhere: p.everywhere.then_some(by) };
        let e = db::erase(&mut self.store, &ids, how).map_err(err)?;
        if !p.dry_run {
            log::info!("dbd: erased {} documents for {by}", e.docs);
            self.erased();
        }
        let answer = EraseResult {
            docs: e.docs,
            synced: e.synced,
            bytes: e.bytes,
            blobs: e.blobs,
            blob_bytes: e.blob_bytes,
        };
        Ok((to_value(answer), if p.dry_run { Vec::new() } else { ids }))
    }

    /// Have what erased documents left behind cleared away ([`finish_erasing`]), or do it
    /// here if there are no restore points.
    fn erased(&mut self) {
        if self.points.is_some() {
            return self.erasing.notify_one();
        }
        match self.store.leaving() {
            Ok(leaving) => drop(self.finish_erasing(&leaving, None)),
            Err(e) => log::error!("dbd: what erased documents left: {e}"),
        }
    }

    /// Delete the files of erased documents. Returns whether that went well.
    fn finish_erasing(&mut self, leaving: &db::Leaving, forgotten: Option<&db::Forgotten>) -> bool {
        match db::finish_erasing(&mut self.store, &self.blobs, leaving, forgotten) {
            Ok((files, bytes)) => log::info!("dbd: deleted {files} erased files ({} KB)", bytes >> 10),
            Err(e) => {
                log::error!("dbd: deleting erased files: {e}");
                return false;
            }
        }
        true
    }

    /// `add_blob`: record a blob whose file was just written.
    fn add_blob(&mut self, hash: &str, size: u64) -> Result<Value, BusError> {
        // The same bytes were stored already, and erased since the upload found them.
        if !self.blobs.path(hash).map_err(err)?.exists() {
            return Err(error(code::BUSY, format!("blob {hash} was being erased; store it again")));
        }
        reply(self.store.add_blob(hash, size).map(blob_info))
    }

    /// `restore_points` and `take_restore_point`.
    fn points_method(&mut self, method: &str) -> Result<Value, BusError> {
        let points = self.restore_points()?;
        if method == method::TAKE_RESTORE_POINT {
            let taken = points.take().map_err(err)?.map(point_info);
            return Ok(to_value(TakeRestorePointResult { taken }));
        }
        let points = points.points();
        let list = points.list().map_err(err)?.into_iter().map(point_info).collect();
        Ok(to_value(RestorePointsResult { points: list, bytes: points.bytes().map_err(err)? }))
    }

    /// `go_back`: documents as they were in a restore point. What's here now goes
    /// into a point of its own first, beside the change set that undoes it.
    fn go_back(&mut self, origin: &str, params: Value) -> Result<Value, BusError> {
        let p: GoBackParams = parse(params)?;
        let points = self.restore_points()?;
        let mut docs = match &p.file {
            None => points.points().read(p.taken, p.docs.as_deref()).map_err(err)?,
            Some(file) => {
                let (backup, _) = points.backup(file).map_err(err)?;
                for hash in backup.blobs(p.taken).map_err(err)? {
                    let path = self.blobs.path(&hash).map_err(err)?;
                    let size = std::fs::metadata(&path)
                        .map_err(|e| error(code::NOT_FOUND, format!("blob {hash}: {e}")))?
                        .len();
                    self.store.add_blob(&hash, size).map_err(err)?;
                }
                backup.read(p.taken, p.docs.as_deref()).map_err(err)?
            }
        };
        // Erased, and not out of the points yet.
        let leaving = self.store.leaving().map_err(err)?;
        docs.retain(|d| !leaving.ids.contains_key(&d.id));
        points.take().map_err(err)?;
        let done = self
            .store
            .go_back(&docs, p.replace.then_some(&restore_points::left_out()), origin)
            .map_err(err)?;
        log::info!(
            "dbd: went back to restore point {}: {} documents changed, {} brought back, {} deleted, {} the same",
            p.taken,
            done.changed,
            done.brought_back,
            done.deleted,
            done.same
        );
        Ok(to_value(GoBackResult {
            change_set: done.change_set,
            changed: done.changed,
            brought_back: done.brought_back,
            deleted: done.deleted,
            same: done.same,
        }))
    }

    fn restore_points(&self) -> Result<Arc<RestorePoints>, BusError> {
        self.points.clone().ok_or_else(|| error(code::INTERNAL, "there are no restore points here"))
    }

    /// One batch of `trim`.
    fn trim(&mut self, origin: &str, params: Value) -> Result<Value, BusError> {
        let p: TrimParams = parse(params)?;
        let q = Query { filter: p.filter, ..Query::all(p.doc_type) };
        let after = p.after.unwrap_or(0);
        let done = self.store.trim(&q, &p.unset, after, p.limit.unwrap_or(TRIM_BATCH), origin);
        reply(done.map(|t| TrimResult {
            looked_at: t.looked_at,
            trimmed: t.trimmed,
            bytes_before: t.bytes_before,
            bytes_after: t.bytes_after,
            next: t.next,
        }))
    }

    /// `bodies`: where documents' large fields are kept.
    fn bodies(&mut self, params: Value) -> Result<Value, BusError> {
        let p: BodiesParams = parse(params)?;
        let layout = match p.apart {
            None => self.store.bodies_layout(),
            Some(apart) => self.store.keep_bodies_apart(apart),
        };
        let layout = layout.map_err(err)?;
        if p.apart.is_some() && layout.left.is_some() {
            log::info!(
                "dbd: moving documents' bodies {} the JSON copy",
                if layout.apart { "out of" } else { "back into" }
            );
            self.bodies.notify_one();
        }
        Ok(to_value(BodiesResult { apart: layout.apart, left: layout.left }))
    }

    /// Rewrite the database file without its free pages, if there's room for the
    /// copy.
    fn vacuum(&mut self) -> Result<Value, BusError> {
        let path = self.store.connection().path().filter(|p| !p.is_empty()).map(std::path::PathBuf::from);
        if let Some(dir) = path.as_deref().and_then(std::path::Path::parent) {
            let need = self.store.vacuumed_bytes().map_err(err)?;
            let free = disk::free(dir).map_err(|e| error(code::INTERNAL, e.to_string()))?;
            // The copy, and a margin for everything else still writing to the disk.
            let wanted = need + need / 20 + VACUUM_MARGIN;
            if free < wanted {
                return Err(err(Error::Io(format!(
                    "no room to vacuum: the copy needs about {} MB, and {} MB is free",
                    wanted >> 20,
                    free >> 20
                ))));
            }
        }
        let started = std::time::Instant::now();
        let done = {
            let _closed = self.readers.as_ref().map(|r| r.close());
            self.store.vacuum()
        };
        if let Ok(v) = &done {
            log::info!(
                "dbd: vacuumed the database from {} to {} MB in {:.0?}",
                v.bytes_before >> 20,
                v.bytes_after >> 20,
                started.elapsed()
            );
        }
        reply(done.map(|v| VacuumResult { bytes_before: v.bytes_before, bytes_after: v.bytes_after }))
    }

    /// `cache_blob`: keep a stored blob as a cached copy for a document.
    fn cache_blob(&mut self, params: Value) -> Result<Value, BusError> {
        let p: CacheBlobParams = parse(params)?;
        reply(self.store.cache_blob(&p.hash, &p.doc, p.expires))
    }

    /// `clear_cache`: let every cached blob go now, deleting the files nothing
    /// else needs.
    fn clear_cache(&mut self) -> Result<Value, BusError> {
        let gone = self.store.clear_cache().map_err(err)?;
        let mut freed = CacheUsageResult::default();
        for (hash, size) in gone {
            if let Err(e) = self.blobs.remove(&hash) {
                log::warn!("dbd: deleting cached blob {hash}: {e}");
            }
            freed.blobs += 1;
            freed.bytes += size;
        }
        log::info!("dbd: cleared the cache: {} blobs, {} KB", freed.blobs, freed.bytes >> 10);
        Ok(to_value(freed))
    }

    /// `missing_blobs`: which of the hashes aren't stored.
    /// Sync between devices, for backupd (`docs/sync-protocol.md`).
    fn sync(&mut self, method: &str, params: Value) -> Result<Value, BusError> {
        match method {
            method::SYNC_TYPES => reply(self.store.sync_types().map(|types| SyncTypes { types })),
            method::SET_SYNC_TYPES => {
                let p: SyncTypes = parse(params)?;
                let types: Vec<&str> = p.types.iter().map(String::as_str).collect();
                reply(self.store.set_sync_types(&types).map(|()| Value::Null))
            }
            method::SYNC_OUTGOING => {
                let p: SyncOutgoingParams = parse(params)?;
                let out = self
                    .store
                    .sync_outgoing_within(p.limit, p.max_bytes.min(SYNC_BATCH_BYTES))
                    .map_err(err)?;
                Ok(to_value(SyncOutgoing {
                    versions: out.versions().iter().map(hex::encode).collect(),
                    from: Some(out.from()),
                    through: out.through(),
                    records: out
                        .records
                        .into_iter()
                        .map(|r| SyncRecord {
                            id: r.id,
                            doc_type: r.doc_type,
                            created: r.created,
                            updated: r.updated,
                            bytes: hex::encode(r.bytes),
                        })
                        .collect(),
                }))
            }
            method::SYNC_SENT => {
                let p: SyncSentParams = parse(params)?;
                if p.ids.len() != p.versions.len() {
                    return Err(error(bus_code::BAD_REQUEST, "ids and versions differ in length"));
                }
                let versions = p
                    .versions
                    .iter()
                    .map(|v| hex::decode(v).map_err(|_| error(bus_code::BAD_REQUEST, "a version isn't hex")))
                    .collect::<Result<Vec<_>, _>>()?;
                let sent: Vec<(&str, &[u8])> =
                    p.ids.iter().map(String::as_str).zip(versions.iter().map(Vec::as_slice)).collect();
                reply(self.store.sync_mark_sent(&sent, p.from, p.through).map(|()| Value::Null))
            }
            _ => {
                let p: SyncImportParams = parse(params)?;
                let types = self.store.sync_types().map_err(err)?;
                let mut done = SyncImported::default();
                for r in p.records {
                    if !types.contains(&r.doc_type) {
                        done.ignored += 1;
                        continue;
                    }
                    let Ok(bytes) = hex::decode(&r.bytes) else {
                        done.skipped.push(SyncSkipped { id: r.id, why: "its bytes aren't hex".into() });
                        continue;
                    };
                    let record = db::Record {
                        id: r.id,
                        doc_type: r.doc_type,
                        created: r.created,
                        updated: r.updated,
                        bytes,
                    };
                    match self.store.sync_import(&record, &p.origin) {
                        Ok(true) => done.changed += 1,
                        Ok(false) => done.unchanged += 1,
                        Err(e) => done.skipped.push(SyncSkipped { id: record.id, why: e.to_string() }),
                    }
                }
                match db::let_go(&mut self.store) {
                    Ok(e) if e.docs > 0 => {
                        log::info!("dbd: {} documents were erased on another device", e.docs);
                        self.erased();
                    }
                    Ok(_) => {}
                    // The documents are gone; the daily compaction tries their files again.
                    Err(e) => log::error!("dbd: files of documents erased on another device: {e}"),
                }
                Ok(to_value(done))
            }
        }
    }

    fn missing_blobs(&self, params: Value) -> Result<Value, BusError> {
        let p: MissingBlobsParams = parse(params)?;
        if p.hashes.len() > MAX_MISSING_BLOBS {
            return Err(error(bus_code::BAD_REQUEST, format!("at most {MAX_MISSING_BLOBS} hashes")));
        }
        reply(self.store.missing_blobs(&p.hashes).map(|missing| MissingBlobsResult { missing }))
    }

    fn get_blob(&self, hash: &str, caller: &Caller, grants: &Grants) -> Result<(Value, OwnedFd), BusError> {
        match caller {
            Caller::App(app) => check_blob(&self.store, &scope(app, grants), hash)?,
            Caller::ViewAs { .. } => {
                return Err(error(bus_code::BAD_REQUEST, "get_blob doesn't take view_as"));
            }
            Caller::System(_) => {}
        }
        let info = reply(self.store.blob_info(hash).map(blob_info))?;
        let file = self.blobs.open(hash).map_err(err)?;
        Ok((info, OwnedFd::from(file)))
    }
}

/// A job that takes longer than this is logged as a warning when it finishes: on the
/// store's thread nothing else is written meanwhile, so callers time out.
const SLOW_JOB: Duration = Duration::from_secs(2);

/// One that takes longer than this, with its wait, is logged for debugging: long
/// enough to notice.
const LATE_JOB: Duration = Duration::from_millis(100);

/// Erase the mail deleted long enough ago, a batch at a time, logging what went.
async fn purge(jobs: &WeakJobs) {
    let started = tokio::time::Instant::now();
    let mut total = db::Purged::default();
    let mut after = 0;
    loop {
        let Some(jobs) = jobs.upgrade() else { return };
        let (done, answer) = oneshot::channel();
        if jobs.send(Job::Purge { after, done }).await.is_err() {
            return;
        }
        drop(jobs);
        match answer.await {
            Ok(Ok(p)) => {
                total.docs += p.docs;
                total.bytes += p.bytes;
                let Some(next) = p.next else { break };
                after = next;
            }
            // What's left goes another day.
            Ok(Err(e)) => {
                log::error!("dbd: erasing deleted mail and clips: {e}");
                break;
            }
            Err(_) => return,
        }
        tokio::time::sleep(PURGE_PAUSE).await;
    }
    if total.docs > 0 {
        log::info!(
            "dbd: erased {} deleted mail and clip documents ({} MB) in {:.1} s",
            total.docs,
            total.bytes >> 20,
            started.elapsed().as_secs_f64()
        );
    }
}

/// Each time documents were erased, take them out of the restore points and delete their
/// files. Every point is read for it, off the store's thread: on it, each erase held dbd
/// for 9 to 17 s on the Pi, which had 26 points of 6,700 documents (2027-01-02).
async fn finish_erasing(points: Arc<RestorePoints>, erasing: Arc<Notify>, jobs: WeakJobs) {
    let mut failed = false;
    loop {
        if failed {
            let _ = tokio::time::timeout(ERASE_AGAIN, erasing.notified()).await;
        } else {
            erasing.notified().await;
        }
        if jobs.upgrade().is_none() {
            return;
        }
        let started = Instant::now();
        let from = points.clone();
        let found = tokio::task::spawn_blocking(move || from.forget()).await;
        failed = match found {
            Ok(Ok(None)) => false,
            Ok(Ok(Some((leaving, forgotten)))) => {
                log::info!(
                    "dbd: {} erased documents left the restore points in {:.1} s ({} KB)",
                    leaving.ids.len(),
                    started.elapsed().as_secs_f64(),
                    forgotten.bytes >> 10
                );
                match ask(&jobs, |done| Job::FinishErasing { leaving, forgotten, done }).await {
                    Ok(ok) => !ok,
                    Err(Gone) => return,
                }
            }
            Ok(Err(e)) => {
                log::error!("dbd: taking erased documents out of restore points: {e}");
                true
            }
            Err(_) => return,
        };
    }
}

/// Thin history out, a batch of documents at a time, so other requests are
/// answered in between: in one go it held dbd for 5 s on the Pi, twice a day
/// (2027-01-01). [`Job::Compact`] finishes the compaction after it.
async fn thin(jobs: &WeakJobs) {
    let mut after = 0;
    loop {
        let Some(jobs) = jobs.upgrade() else { return };
        let (done, answer) = oneshot::channel();
        if jobs.send(Job::Thin { after, done }).await.is_err() {
            return;
        }
        drop(jobs);
        match answer.await {
            Ok(Ok(db::Thinned { next: Some(next), .. })) => after = next,
            Ok(Ok(_)) => return,
            // What's left goes another day.
            Ok(Err(e)) => {
                log::error!("dbd: thinning history: {e}");
                return;
            }
            Err(_) => return,
        }
        tokio::time::sleep(PURGE_PAUSE).await;
    }
}

/// Logs the job it was started for if that took longer than [`SLOW_JOB`] or
/// [`LATE_JOB`].
struct SlowJob {
    /// How long it waited its turn.
    waited: Duration,
    started: Instant,
    what: String,
}

impl SlowJob {
    fn start(job: &Job, sent: Instant) -> SlowJob {
        let started = Instant::now();
        let short = |v: &Value| {
            let t = v.to_string();
            match t.char_indices().nth(300) {
                Some((at, _)) => format!("{}…", &t[..at]),
                None => t,
            }
        };
        let what = match job {
            Job::Call { caller, method, params, .. } => format!("{method} for {caller:?}: {}", short(params)),
            Job::Watch { caller, params, .. } => format!("watch for {caller:?}: {}", short(params)),
            Job::Grants(_) => "grants changed".into(),
            Job::Unwatch { .. } => "unwatch".into(),
            Job::Flush(_) => "refreshing live queries".into(),
            Job::Check => "hourly check".into(),
            Job::Purge { .. } => "erasing deleted mail".into(),
            Job::Thin { .. } => "thinning history".into(),
            Job::Compact => "compact".into(),
            Job::AddBlob { .. } => "add blob".into(),
            Job::GetBlob { .. } => "get blob".into(),
            Job::BuildingIndex(_) => "building index".into(),
            Job::IndexBuilt(index) => format!("index {} built", index.name),
            Job::FillTitles(_) => "fill titles".into(),
            Job::MoveBodies(_) => "moving bodies".into(),
            Job::ReleasePages(_) => "giving pages back".into(),
            Job::FinishErasing { .. } => "deleting erased files".into(),
        };
        // What SQLite does from here on is this job's.
        db::spent::take();
        SlowJob { waited: started - sent, started, what }
    }
}

impl Drop for SlowJob {
    fn drop(&mut self) {
        let took = self.started.elapsed();
        if took >= SLOW_JOB {
            // Where it went (#1433): what's not in the statements was outside SQLite.
            log::warn!(
                "dbd: slow: {:.1} s on {} [after waiting {:.1} s; {}]",
                took.as_secs_f64(),
                self.what,
                self.waited.as_secs_f64(),
                db::spent::take()
            );
        } else if took + self.waited >= LATE_JOB {
            log::debug!("dbd: {took:.0?} after waiting {:.0?} on {}", self.waited, self.what);
        }
    }
}

/// Counts a write as done when dropped.
struct Done<'a>(&'a Writes);

impl Drop for Done<'_> {
    fn drop(&mut self) {
        self.0.done();
    }
}

/// The store's thread: runs jobs in order until the queue closes.
fn work(
    mut w: Worker,
    mut queue: mpsc::Receiver<(Instant, Job)>,
    parts: Parts,
    flush: &Notify,
    writes: &Writes,
    load: &Load,
) {
    let mut grants = Grants::new();
    // The app behind each of its live queries, and the query it asked for.
    let mut app_watches: HashMap<u64, (String, Query)> = HashMap::new();
    // Who's reading through each `view_as` live query.
    let mut viewers: HashMap<u64, Caller> = HashMap::new();
    let mut watches = match Watches::new(&w.store) {
        Ok(w) => w,
        Err(e) => {
            log::error!("dbd: cannot start live queries: {e}");
            return;
        }
    };
    while let Some((sent, job)) = queue.blocking_recv() {
        let _slow = SlowJob::start(&job, sent);
        let _done = readers::is_write(&job).then(|| Done(writes));
        load.count(&job);
        let _working = load.store.work();
        match job {
            Job::Call { caller, method, params, reply } => {
                let answer = match method.as_str() {
                    m if readers::is_read(m) => {
                        let _ = reply.send(w.read(&caller, &grants, m, params));
                        continue;
                    }
                    method::RESTORE_POINTS | method::TAKE_RESTORE_POINT if may_store(&caller, &grants) => {
                        w.points_method(&method)
                    }
                    method::ERASE => w.erase(&caller, &grants, params).map(|(answer, gone)| {
                        if !gone.is_empty() && !watches.is_empty() {
                            watches.erased(&w.store, &gone, &mut |id, part| parts.send(id, part));
                        }
                        answer
                    }),
                    method::GO_BACK if matches!(caller, Caller::System(_)) => {
                        let Caller::System(origin) = &caller else { unreachable!("matched") };
                        w.go_back(origin, params)
                    }
                    method::COMPACT if matches!(caller, Caller::System(_)) => {
                        crate::reply(w.compact().map(|c| CompactResult {
                            versions: c.versions,
                            change_sets: c.change_sets,
                            blobs: c.blobs,
                            blob_bytes: c.blob_bytes,
                        }))
                    }
                    method::TRIM if matches!(caller, Caller::System(_)) => {
                        let Caller::System(origin) = &caller else { unreachable!("matched") };
                        w.trim(origin, params)
                    }
                    method::VACUUM if matches!(caller, Caller::System(_)) => w.vacuum(),
                    method::BODIES if matches!(caller, Caller::System(_)) => w.bodies(params),
                    method::CACHE_BLOB if matches!(caller, Caller::System(_)) => w.cache_blob(params),
                    method::CLEAR_CACHE if may_store(&caller, &grants) => w.clear_cache(),
                    method::CLEAR_CACHE => Err(cache_denied(&method)),
                    method::SYNC_TYPES
                    | method::SET_SYNC_TYPES
                    | method::SYNC_OUTGOING
                    | method::SYNC_SENT
                    | method::SYNC_IMPORT
                        if matches!(caller, Caller::System(_)) =>
                    {
                        w.sync(&method, params)
                    }
                    _ => handle(&mut w.store, &caller, &grants, &method, params),
                };
                let _ = reply.send(answer.map(Answer::Value));
                if !watches.is_empty() {
                    flush.notify_one();
                }
            }
            Job::Check => {
                if let Err(e) = w.store.optimize() {
                    log::error!("dbd: refreshing query statistics: {e}");
                }
                w.new_statistics();
            }
            Job::Purge { after, done } => {
                let _ = done.send(w.purge(after));
            }
            Job::Thin { after, done } => {
                let _ = done.send(w.thin(after));
            }
            Job::Compact => {
                if let Err(e) = w.compact() {
                    log::error!("dbd: compacting history: {e}");
                }
            }
            Job::AddBlob { hash, size, reply: r } => {
                let _ = r.send(w.add_blob(&hash, size).map(Answer::Value));
            }
            Job::GetBlob { hash, caller, reply } => {
                let _ = reply.send(w.get_blob(&hash, &caller, &grants));
            }
            Job::BuildingIndex(building) => {
                if let Err(e) = w.store.building_index(building) {
                    log::error!("dbd: setting the busy timeout: {e}");
                }
            }
            Job::IndexBuilt(index) => {
                if let Err(e) = w.store.index_built(&index) {
                    log::error!("dbd: gathering statistics on index {}: {e}", index.name);
                }
                w.new_statistics();
            }
            Job::FillTitles(more) => {
                let filled = w.store.fill_titles(db::find::FILL_BATCH).unwrap_or_else(|e| {
                    // Busy (another connection is writing) is worth another try;
                    // anything else would fail again.
                    log::warn!("dbd: filling in titles: {e}");
                    matches!(e, Error::Busy)
                });
                let _ = more.send(filled);
            }
            Job::MoveBodies(more) => {
                let left = w.store.move_bodies().unwrap_or_else(|e| {
                    log::warn!("dbd: moving documents' bodies: {e}");
                    matches!(e, Error::Busy)
                });
                let _ = more.send(left);
            }
            Job::ReleasePages(more) => {
                let left = w.store.release_pages(RELEASE_PAGES).unwrap_or_else(|e| {
                    log::warn!("dbd: giving free pages back: {e}");
                    false
                });
                let _ = more.send(left);
            }
            Job::FinishErasing { leaving, forgotten, done } => {
                let _ = done.send(w.finish_erasing(&leaving, Some(&forgotten)));
            }
            Job::Grants(table) => {
                // Re-run the live queries of every app whose grants changed.
                let changed: Vec<(u64, Query)> = app_watches
                    .iter()
                    .filter(|(_, (app, _))| grants.get(app) != table.get(app))
                    .map(|(&id, (app, q))| (id, scope(app, &table).query(q)))
                    .collect();
                grants = table;
                if let Some(r) = &w.readers {
                    r.set_grants(&grants);
                }
                // A reader that may no longer look stops.
                viewers.retain(|&id, by| match may_view(by, &grants) {
                    Ok(()) => true,
                    Err(e) => {
                        watches.remove(id);
                        parts.end(id, e);
                        false
                    }
                });
                let changed: Vec<(u64, Query)> =
                    changed.into_iter().filter(|(id, _)| watches.contains(*id)).collect();
                if !changed.is_empty() {
                    watches.requery(&w.store, changed, &mut |id, part| parts.send(id, part));
                }
                app_watches.retain(|id, _| watches.contains(*id));
            }
            Job::Watch { id, caller, params } => {
                let added = if watches.len() >= MAX_WATCHES {
                    let why = format!("more than {MAX_WATCHES} live queries");
                    Err(error(bus_code::LIMIT_EXCEEDED, why))
                } else {
                    parse::<Query>(params).and_then(|q| {
                        let may = scoped(&caller, &grants, &q)?;
                        watches.add(&w.store, id, may, &mut |id, part| parts.send(id, part)).map_err(err)?;
                        Ok(q)
                    })
                };
                match (added, caller) {
                    (Err(e), _) => parts.end(id, e),
                    (Ok(_), Caller::System(_)) => {}
                    (Ok(q), Caller::App(app)) => {
                        app_watches.insert(id, (app, q));
                    }
                    (Ok(q), Caller::ViewAs { by, app }) => {
                        app_watches.insert(id, (app, q));
                        viewers.insert(id, *by);
                    }
                }
            }
            Job::Unwatch { id } => {
                watches.remove(id);
                app_watches.remove(&id);
                viewers.remove(&id);
            }
            Job::Flush(done) => {
                if let Err(e) = watches.refresh(&w.store, &mut |id, part| parts.send(id, part)) {
                    log::error!("dbd: refreshing live queries: {e}");
                }
                let _ = done.send(());
            }
        }
    }
}

/// How long the index builder waits before trying again when it can't get the
/// write lock (a burst of writes kept it out for its whole busy timeout).
const BUILD_RETRY: Duration = Duration::from_secs(10);

/// A build shorter than this has writes wait for it, rather than be refused.
const QUICK_BUILD: Duration = Duration::from_secs(2);

/// How long after building an index in the place of one that does until then, for what
/// others want to write: a system that changes what they hold builds dozens.
const REPLACE_PAUSE: Duration = Duration::from_secs(20);

/// Build the schema indexes the store was too big to build as it opened, on
/// its own connection, one at a time, telling the store's thread as each is done.
///
/// Each build is one write transaction that reads every document, so for as long
/// as it takes the store can't write: writes wait if that's likely to be quick, or else
/// fail fast as `busy`. What it needs is read beforehand, to make it quick. Reads and
/// live queries carry on (WAL readers don't wait for the writer), answered without the
/// index, or with the one it replaces, until it's done.
fn build_indexes(builder: &db::schemas::IndexBuilder, missing: Vec<db::schemas::Index>, jobs: &WeakJobs) {
    // Jobs for the store's thread, in order; false once it has gone.
    let send = |job| jobs.upgrade().is_some_and(|jobs| jobs.blocking_send(job).is_ok());
    for index in missing {
        let quick = quick_to_build(builder, &index);
        let replaces = builder.replaces(&index).unwrap_or(false);
        // Writes stop waiting long for the lock first, so none holds up the store's
        // thread for the whole busy timeout while the build has it.
        if !send(Job::BuildingIndex(!quick)) {
            return;
        }
        let writes = if quick { "wait" } else { "will be refused as busy" };
        log::info!("dbd: building index {} (writes {writes} until it's done)", index.name);
        let started = std::time::Instant::now();
        let built = loop {
            match builder.build(&index) {
                Ok(()) => break true,
                Err(Error::Busy) => std::thread::sleep(BUILD_RETRY),
                Err(e) => {
                    log::error!("dbd: building index {}: {e}", index.name);
                    break false;
                }
            }
        };
        if !send(Job::BuildingIndex(false)) || !built {
            return;
        }
        log::info!("dbd: built index {} in {:.1} s", index.name, started.elapsed().as_secs_f64());
        if !send(Job::IndexBuilt(index)) {
            return;
        }
        if replaces {
            std::thread::sleep(REPLACE_PAUSE);
        }
    }
}

/// Read what building `index` reads, and say whether that will be quick: the second time,
/// if the first had to read the disk.
fn quick_to_build(builder: &db::schemas::IndexBuilder, index: &db::schemas::Index) -> bool {
    (0..2).any(|_| {
        let started = Instant::now();
        builder.read_ahead(index).is_ok() && started.elapsed() < QUICK_BUILD
    })
}

/// Bytes of live query parts waiting to be sent, past which the store's thread waits
/// for the bus to take some, rather than hold a whole big result. The bus reads as
/// fast as it can whatever the client does, so see [`Pace`] too.
const PARTS_WAITING: usize = MAX_FRAME_BYTES as usize;

/// How much of one result goes out at once: half of what the bus lets a client fall
/// behind (its `OUTBOX_BYTES`, 16 MiB) before it drops the connection.
const AT_ONCE: usize = 8 << 20;
/// Bytes a second after that. A Pi 4 client took 5.5 MB/s while it printed them.
const PER_SECOND: usize = 5 << 20;
/// The most one result is slowed by, as writes wait meanwhile: enough for one of 33 MiB.
const MOST_SLOWED: Duration = Duration::from_secs(5);

/// Slows the parts of a live query result over [`AT_ONCE`] to a rate its client can
/// take, as the bus drops one that's too far behind and never says how far it is.
struct Pace {
    /// The live query whose parts went out last.
    id: u64,
    /// Bytes of it its client may still have to read, as of `at`.
    ahead: usize,
    at: Instant,
    /// How long it has been slowed by, of [`MOST_SLOWED`].
    slowed: Duration,
}

impl Pace {
    fn new(at: Instant) -> Pace {
        Pace { id: 0, ahead: 0, at, slowed: Duration::ZERO }
    }

    /// How long to wait before sending `bytes` more of `id`'s result.
    fn wait(&mut self, id: u64, bytes: usize, now: Instant) -> Duration {
        let taken = (now.saturating_duration_since(self.at).as_secs_f64() * PER_SECOND as f64) as usize;
        let ahead = if id == self.id { self.ahead.saturating_sub(taken) } else { 0 };
        let slowed = if ahead > 0 { self.slowed } else { Duration::ZERO };
        let over = (ahead + bytes).saturating_sub(AT_ONCE);
        let wait = Duration::from_secs_f64(over as f64 / PER_SECOND as f64).min(MOST_SLOWED - slowed);
        *self = Pace { id, ahead: ahead + bytes, at: now, slowed: slowed + wait };
        wait
    }
}

/// Sends live query parts from the store's thread to the bus side.
struct Parts {
    queue: mpsc::UnboundedSender<(u64, Part)>,
    /// What's left of [`PARTS_WAITING`].
    room: Arc<Semaphore>,
    pace: RefCell<Pace>,
    runtime: tokio::runtime::Handle,
}

impl Parts {
    /// Send one part of live query `id`, once there's room, or the error that ended it.
    fn send(&self, id: u64, part: db::Result<String>) {
        match part {
            Ok(json) => {
                std::thread::sleep(self.pace.borrow_mut().wait(id, json.len(), Instant::now()));
                let bytes = json.len().min(PARTS_WAITING) as u32;
                let room = self.runtime.block_on(self.room.clone().acquire_many_owned(bytes));
                let _ = self.queue.send((id, Part::Frame(json, room.expect("never closed"))));
            }
            Err(e) => self.end(id, err(e)),
        }
    }

    fn end(&self, id: u64, why: BusError) {
        let _ = self.queue.send((id, Part::End(why)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn only_a_big_live_query_result_is_slowed() {
        let start = Instant::now();
        let mut pace = Pace::new(start);
        let part = 1 << 20;
        // The first 8 MiB of each result go at once.
        for id in [1, 2] {
            for _ in 0..8 {
                assert_eq!(pace.wait(id, part, start), Duration::ZERO);
            }
        }
        // Then a part each fifth of a second, however long making it took.
        let mut now = start;
        for made_in in [0, 50, 150] {
            now += Duration::from_millis(made_in);
            let wait = pace.wait(2, part, now);
            assert_eq!((wait.as_secs_f64() * 1e3).round() as u64, 200 - made_in);
            now += wait;
        }
        // Its later changes are small, or a while after.
        now += Duration::from_secs(2);
        assert_eq!(pace.wait(2, part, now), Duration::ZERO);
        // A huge one holds writes up for only so long.
        let mut slowed = Duration::ZERO;
        for _ in 0..500 {
            let wait = pace.wait(3, part, now);
            (now, slowed) = (now + wait, slowed + wait);
        }
        assert_eq!(slowed, MOST_SLOWED);
    }

    /// Make a write at each of `at` (ms, in order), with flushes that take `takes` ms.
    /// Returns when each flush started, and how many writes there were by then.
    async fn flushes(at: &[u64], takes: u64) -> Vec<(u64, usize)> {
        let start = tokio::time::Instant::now();
        let asked = Notify::new();
        let (made, seen) = (Cell::new(0), RefCell::new(Vec::new()));
        let writes = async {
            for &ms in at {
                tokio::time::sleep_until(start + Duration::from_millis(ms)).await;
                made.set(made.get() + 1);
                asked.notify_one();
            }
            // Long enough for any flush still to come.
            tokio::time::sleep(Duration::from_secs(5)).await;
        };
        let flush = || {
            seen.borrow_mut().push((start.elapsed().as_millis() as u64, made.get()));
            async {
                tokio::time::sleep(Duration::from_millis(takes)).await;
                Ok(())
            }
        };
        tokio::select! {
            biased; // a write goes before a flush at the same time
            () = writes => {}
            () = flush_after_writes(&asked, flush) => unreachable!("no flush fails"),
        }
        seen.into_inner()
    }

    #[tokio::test(start_paused = true)]
    async fn a_lone_write_is_flushed_at_once() {
        // Also the next, once BATCH has passed.
        assert_eq!(flushes(&[100, 200, 217], 0).await, [(100, 1), (200, 2), (217, 3)]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_burst_is_flushed_once_a_batch_and_its_last_write_covered() {
        // 50 writes a millisecond apart, and none for those already covered.
        let at: Vec<u64> = (100..150).collect();
        assert_eq!(flushes(&at, 0).await, [(100, 1), (116, 17), (132, 33), (148, 49), (164, 50)]);
        // All at once: one straight away, and at most one more.
        let seen = flushes(&[100; 50], 0).await;
        assert!(seen.len() <= 2, "{seen:?}");
        assert_eq!(seen.last().unwrap().1, 50, "{seen:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn slow_flushes_leave_a_batch_between_them() {
        // 40 ms each, with a write every 5 ms: one every 56 ms, not back to back.
        let at: Vec<u64> = (0..60).map(|n| 100 + n * 5).collect();
        let seen = flushes(&at, 40).await;
        assert!(seen.windows(2).all(|w| w[1].0 - w[0].0 >= 56), "{seen:?}");
        assert_eq!(seen.last().unwrap().1, 60, "{seen:?}");
        // One write during a flush gets another.
        assert_eq!(flushes(&[100, 110], 40).await, [(100, 1), (156, 2)]);
    }
}
