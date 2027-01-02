// The database, through the `db` service. Documents are JSON objects of a named
// type; queries filter, order and limit them (see protocol.ts `Query`).

import { request, stream } from "./bus.ts";
import type { AtResult, DeletedParams, DeletedResult, DiffResult, Doc, DocsResult, EraseResult, FieldChangeInfo, FindResult, Hit, HistoryResult, LinksResult, MissingBlobsResult, Query, SearchResult, TimelineParams, TimelineResult, UndoResult, VersionInfo, WatchEvent } from "./protocol.ts";
import { signal, untrack } from "./signals.ts";

export type Data = Record<string, unknown>;

export function query(q: Query): Promise<Doc[]> {
  return request<DocsResult>("db", "query", q).then((r) => r.docs);
}

export function get(id: string): Promise<Doc> {
  return request<Doc>("db", "get", { id });
}

/** Create a document of `type`. */
export function put(type: string, data: Data = {}): Promise<Doc> {
  return request<Doc>("db", "create", { type, data });
}

/** Apply a JSON merge patch (a `null` value deletes the field). */
export function update(id: string, patch: Data): Promise<Doc> {
  return request<Doc>("db", "update", { id, patch });
}

/** Which of `hashes` aren't stored any more: cached blobs (pictures from the
 * web) that dbd has let go, so the app can ask for them again. */
export function missingBlobs(hashes: readonly string[]): Promise<string[]> {
  if (hashes.length === 0) return Promise.resolve([]);
  return request<MissingBlobsResult>("db", "missing_blobs", { hashes: hashes.slice(0, 500) }).then((r) => r.missing);
}

/** Delete a document. Its history stays: the change set returned undoes it. */
export function remove(id: string): Promise<number> {
  return request<UndoResult>("db", "delete", { id }).then((r) => r.change_set);
}

/** The most documents one `erase` request takes (MAX_ERASE in crates/protocol). */
const ERASE_BATCH = 1000;
/** Many big files and restore points take a while on an SD card. */
const ERASE_TIMEOUT = 5 * 60 * 1000;

export interface EraseOptions {
  /** Erase documents that sync too, from every device. */
  everywhere?: boolean;
}

/** Remove documents for good, live or already deleted, with their history, their
 * copies in restore points and the blobs nothing else needs. **It can't be
 * undone**, so ask first; `remove` is what a plain Delete does. Resolves to what it
 * freed (`blob_bytes` is what the disk gains). Documents of types that sync
 * (`syncTypes`) are refused, unless `everywhere`: then they and their files go from
 * the user's other devices too, as each hears of it, so say that when asking. */
export function erase(ids: readonly string[], options: EraseOptions = {}): Promise<EraseResult> {
  return eraseAll(ids, false, options);
}

/** What `erase` of these documents would free now, changing nothing: to say so when
 * asking. `synced` is how many would go from the other devices too. */
export function eraseSize(ids: readonly string[], options: EraseOptions = {}): Promise<EraseResult> {
  return eraseAll(ids, true, options);
}

/** Which of the document types this app reads all of sync with the user's other devices. */
export function syncTypes(): Promise<string[]> {
  return request<{ types: string[] }>("db", "sync_types").then((r) => r.types);
}

async function eraseAll(ids: readonly string[], dryRun: boolean, options: EraseOptions): Promise<EraseResult> {
  const total: EraseResult = { docs: 0, synced: 0, bytes: 0, blobs: 0, blob_bytes: 0 };
  for (let i = 0; i < ids.length; i += ERASE_BATCH) {
    const r = await request<EraseResult>("db", "erase", { ids: ids.slice(i, i + ERASE_BATCH), dry_run: dryRun, ...options }, { timeoutMs: ERASE_TIMEOUT });
    total.docs += r.docs;
    total.synced += r.synced;
    total.bytes += r.bytes;
    total.blobs += r.blobs;
    total.blob_bytes += r.blob_bytes;
  }
  return total;
}

/** Revert one of this app's change sets (a delete, say) with a new change set,
 * which is returned and can itself be undone. */
export function undo(changeSet: number): Promise<number> {
  return request<UndoResult>("db", "undo", { change_set: changeSet }).then((r) => r.change_set);
}

/** Edit text field `path` (`body`, `a.b`) as collaborative text: at character
 * `at` (code points), delete `del` characters and insert `insert`. Returns the
 * change set. A plain string field becomes collaborative text on its first splice. */
export function splice(id: string, path: string, at: number, del: number, insert: string): Promise<number> {
  return request<UndoResult>("db", "splice", { id, path, at, delete: del, insert }).then((r) => r.change_set);
}

/** Every version of a document, oldest first. */
export function history(id: string): Promise<VersionInfo[]> {
  return request<HistoryResult>("db", "history", { id }).then((r) => r.versions);
}

/** A document's data as it was after change set `changeSet`. */
export function at(id: string, changeSet: number): Promise<Record<string, unknown>> {
  return request<AtResult>("db", "at", { id, change_set: changeSet }).then((r) => r.data);
}

/** What changed in a document from just after change set `from` (0: from nothing)
 * to just after change set `to`, field by field. */
export function diff(id: string, from: number, to: number): Promise<FieldChangeInfo[]> {
  return request<DiffResult>("db", "diff", { id, from, to }).then((r) => r.changes);
}

/** Every app's change sets, newest first, a page at a time. Needs the `history`
 * capability, as does `undoEdits`; with it, `undo`, `history`, `at`, `diff`, `deleted`
 * and `putBack` take any app's changes and documents. */
export function timeline(params: TimelineParams = {}): Promise<TimelineResult> {
  return request<TimelineResult>("db", "timeline", params);
}

/** Deleted documents, the latest deleted first. Without the `history` capability, only
 * of a `type` that the app may change all of. */
export function deleted(params: Partial<DeletedParams> = {}): Promise<DeletedResult> {
  return request<DeletedResult>("db", "deleted", params);
}

/** Make a document what it was just after change set `changeSet`, bringing it back
 * if it's deleted. Gives the new change set, which `undo` takes. */
export function putBack(id: string, changeSet: number): Promise<number> {
  return request<UndoResult>("db", "put_back", { id, change_set: changeSet }).then((r) => r.change_set);
}

/** Undo one app's edits to a document from change set `from` to `to` as one change
 * set, keeping later ones. */
export function undoEdits(id: string, from: number, to: number): Promise<number> {
  return request<UndoResult>("db", "undo_edits", { id, from, to }).then((r) => r.change_set);
}

/** Keep (or stop keeping) a version through history compaction. */
export function pin(id: string, changeSet: number, pinned = true): Promise<void> {
  return request("db", "pin", { id, change_set: changeSet, pinned }).then(() => undefined);
}

/** What a document links to, and what links to it. */
export function links(id: string): Promise<LinksResult> {
  return request<LinksResult>("db", "links", { id });
}

export function search(text: string, options: { type?: string; limit?: number; fields?: string[] } = {}): Promise<Hit[]> {
  return request<SearchResult>("db", "search", { text, ...options }).then((r) => r.docs);
}

/**
 * Search as the user types: documents whose title starts with or contains the
 * words come first, then (once the last word has 3 letters) documents with them
 * anywhere. The last word is a prefix unless `text` ends in a space. Each hit
 * has a title, a snippet for body matches and only the `fields` asked for, so it
 * is quick enough to call on every keystroke.
 */
export function find(text: string, options: { types?: string[]; limit?: number; fields?: string[]; archived?: boolean } = {}): Promise<Hit[]> {
  return request<FindResult>("db", "find", { text, ...options }).then((r) => r.hits);
}

/** A live query's current result: call it (inside an effect, to follow changes). */
export interface Live {
  (): Doc[];
  /** Whether the first result has arrived. */
  ready(): boolean;
  /** Whether the first result is still on its way: not ready, and no error
   * ended the query. A list it feeds shows "Loading…" meanwhile (`listStatus`). */
  loading(): boolean;
  /** The error that ended it, if one did. */
  error(): Error | undefined;
  /** Stop following the query. */
  close(): void;
}

/** Follow `q`: the result updates as matching documents change. A result or
 * change too big for one message comes in parts marked `more`; the result changes
 * once, when the last has arrived. */
export function live(q: Query): Live {
  const [docs, setDocs] = signal<Doc[]>([]);
  const [ready, setReady] = signal(false);
  const [error, setError] = signal<Error | undefined>(undefined);
  // The result with the parts so far applied, while more are to come.
  let pending: Doc[] | undefined;
  const close = stream<WatchEvent>(
    "db",
    "watch",
    q,
    (part) => {
      pending = applyWatch(pending ?? untrack(docs), part);
      if (part.more) return;
      setDocs(pending);
      pending = undefined;
      setReady(true);
    },
    (e) => e && setError(e),
  );
  const loading = () => !ready() && error() === undefined;
  return Object.assign(() => docs(), { ready, loading, error, close });
}

/** Apply one `watch` part to a result, as WatchEvent's docs describe. */
export function applyWatch(current: Doc[], part: WatchEvent): Doc[] {
  if (part.kind === "initial") return part.docs;
  const removed = new Set(part.removed);
  const changed = new Map(part.changed.map((d) => [d.id, d]));
  const next = current.filter((d) => !removed.has(d.id)).map((d) => changed.get(d.id) ?? d);
  next.push(...part.added);
  if (part.order) {
    const at = new Map(part.order.map((id, i) => [id, i]));
    next.sort((a, b) => (at.get(a.id) ?? 0) - (at.get(b.id) ?? 0));
  }
  return next;
}
