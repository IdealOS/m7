// A stand-in for dbd, in memory: documents of a type, the `where` filters,
// ordering and paging of protocol.ts's `Query`, and live queries that follow
// changes. Enough for an app to show and edit its test data in a browser; no
// history worth the name, no permissions, nothing kept between page loads.
//
// It's plain TypeScript with no DOM, so Node's tests run it too.

export interface Doc {
  id: string;
  type: string;
  created: number;
  updated: number;
  data: Record<string, unknown>;
}

export interface Query {
  type: string;
  fields?: string[];
  limit?: number | null;
  offset?: number | null;
  orderBy?: [string, "asc" | "desc"][];
  where?: Record<string, unknown>;
}

/** An error the bus would send back, with its code. */
export class BusError extends Error {
  code: string;
  constructor(code: string, message: string) {
    super(message);
    this.code = code;
  }
}

type Watcher = { query: Query; send: (part: unknown) => void };

export class MemDb {
  readonly docs = new Map<string, Doc>();
  private watchers = new Set<Watcher>();
  private changeSet = 0;
  private serial = 0;
  /** What a change set did, so `undo` can put it back. */
  private undos = new Map<number, () => void>();

  private now: () => number;

  constructor(now: () => number = () => Date.now()) {
    this.now = now;
  }

  /** Put documents in as they are (seeded test data), without telling watchers. */
  load(docs: readonly Doc[]) {
    for (const d of docs) this.docs.set(d.id, structuredClone(d));
  }

  /** A new id, sorting after the seeded ones, shaped like a UUIDv7. */
  private newId(): string {
    const n = (++this.serial).toString(16).padStart(12, "0");
    const t = Math.floor(this.now()).toString(16).padStart(12, "0");
    return `${t.slice(0, 8)}-${t.slice(8, 12)}-7000-8000-${n}`;
  }

  query(q: Query): Doc[] {
    if (typeof q?.type !== "string") throw new BusError("bad_request", "a query needs a type");
    let docs = [...this.docs.values()].filter((d) => d.type === q.type && matches(d, q.where ?? {}, this));
    docs = sorted(docs, q.orderBy ?? []);
    const offset = q.offset ?? 0;
    const limit = Math.min(q.limit ?? 100, 10_000);
    docs = docs.slice(offset, offset + limit);
    return docs.map((d) => project(d, q.fields));
  }

  get(id: string): Doc {
    const d = this.docs.get(id);
    if (!d) throw new BusError("not_found", `no document ${id}`);
    return structuredClone(d);
  }

  create(type: string, data: Record<string, unknown>): Doc {
    const t = this.now();
    const d: Doc = { id: this.newId(), type, created: t, updated: t, data: structuredClone(data ?? {}) };
    this.docs.set(d.id, d);
    this.changed(() => this.docs.delete(d.id));
    return structuredClone(d);
  }

  update(id: string, patch: Record<string, unknown>): Doc {
    const d = this.docs.get(id);
    if (!d) throw new BusError("not_found", `no document ${id}`);
    const before = structuredClone(d);
    d.data = mergePatch(d.data, patch) as Record<string, unknown>;
    d.updated = Math.max(this.now(), d.updated + 1);
    this.changed(() => this.docs.set(id, before));
    return structuredClone(d);
  }

  remove(id: string): number {
    const d = this.docs.get(id);
    if (!d) throw new BusError("not_found", `no document ${id}`);
    this.docs.delete(id);
    return this.changed(() => this.docs.set(id, d));
  }

  /** Text splice, as `db.splice`: kept as a plain string here. */
  splice(id: string, path: string, at: number, del: number, insert: string): number {
    const d = this.docs.get(id);
    if (!d) throw new BusError("not_found", `no document ${id}`);
    const before = structuredClone(d);
    const chars = Array.from(String(getPath(d.data, path) ?? ""));
    chars.splice(at, del, ...Array.from(insert));
    setPath(d.data, path, chars.join(""));
    d.updated = Math.max(this.now(), d.updated + 1);
    return this.changed(() => this.docs.set(id, before));
  }

  undo(changeSet: number): number {
    const undo = this.undos.get(changeSet);
    if (!undo) throw new BusError("not_found", `no change set ${changeSet}`);
    this.undos.delete(changeSet);
    undo();
    return this.changed(() => {});
  }

  /** Documents whose text has every word of `text`, newest first. */
  search(text: string, type?: string, limit = 50): Doc[] {
    const words = String(text).toLowerCase().split(/\s+/).filter(Boolean);
    return [...this.docs.values()]
      .filter((d) => (!type || d.type === type) && words.every((w) => JSON.stringify(d.data).toLowerCase().includes(w)))
      .sort((a, b) => b.updated - a.updated)
      .slice(0, limit)
      .map((d) => structuredClone(d));
  }

  /** The document types there are, with how many of each. */
  types(): Record<string, number> {
    const counts: Record<string, number> = {};
    for (const d of this.docs.values()) counts[d.type] = (counts[d.type] ?? 0) + 1;
    return counts;
  }

  /** Follow `query`: its result now, then again each time anything changes.
   * Returns a function that stops it. */
  watch(query: Query, send: (part: unknown) => void): () => void {
    const w: Watcher = { query, send };
    this.watchers.add(w);
    send({ kind: "initial", docs: this.query(query), as_of: this.changeSet });
    return () => this.watchers.delete(w);
  }

  private changed(undo: () => void): number {
    const n = ++this.changeSet;
    this.undos.set(n, undo);
    // After the write's answer, as dbd's watch parts come after it.
    queueMicrotask(() => {
      for (const w of this.watchers) {
        try {
          w.send({ kind: "initial", docs: this.query(w.query), as_of: n });
        } catch {
          // A query that can't run now couldn't when it started either.
        }
      }
    });
    return n;
  }
}

/** A value at a dotted path (`from.name`). */
export function getPath(data: unknown, path: string): unknown {
  let v: unknown = data;
  for (const part of path.split(".")) {
    if (v === null || typeof v !== "object") return undefined;
    v = (v as Record<string, unknown>)[part];
  }
  return v;
}

function setPath(data: Record<string, unknown>, path: string, value: unknown) {
  const parts = path.split(".");
  let o: Record<string, unknown> = data;
  for (const p of parts.slice(0, -1)) {
    if (o[p] === null || typeof o[p] !== "object") o[p] = {};
    o = o[p] as Record<string, unknown>;
  }
  o[parts[parts.length - 1]!] = value;
}

/** RFC 7396: a null deletes, an object merges, anything else replaces. */
export function mergePatch(target: unknown, patch: unknown): unknown {
  if (patch === null || typeof patch !== "object" || Array.isArray(patch)) return structuredClone(patch);
  const out: Record<string, unknown> =
    target !== null && typeof target === "object" && !Array.isArray(target) ? { ...(target as Record<string, unknown>) } : {};
  for (const [k, v] of Object.entries(patch)) {
    if (v === null) delete out[k];
    else out[k] = mergePatch(out[k], v);
  }
  return out;
}

/** Whether `a` equals `b` as dbd compares: same type, so `true` isn't `1`. */
function same(a: unknown, b: unknown): boolean {
  if (b === null) return a === null || a === undefined;
  return typeof a === typeof b && a === b;
}

/** The ids `value` links to, anywhere inside it (`{"$link": id}`). */
function linksIn(value: unknown, out: Set<string>) {
  if (Array.isArray(value)) value.forEach((v) => linksIn(v, out));
  else if (value !== null && typeof value === "object") {
    const o = value as Record<string, unknown>;
    if (typeof o.$link === "string") out.add(o.$link);
    for (const v of Object.values(o)) linksIn(v, out);
  }
}

function linksTo(d: Doc, id: string): boolean {
  const out = new Set<string>();
  linksIn(d.data, out);
  return out.has(id);
}

/** Whether document `d` passes filter `where`. */
export function matches(d: Doc, where: Record<string, unknown>, db?: MemDb): boolean {
  for (const [k, v] of Object.entries(where)) {
    switch (k) {
      case "$and":
        if (!(v as Record<string, unknown>[]).every((w) => matches(d, w, db))) return false;
        break;
      case "$or":
        if (!(v as Record<string, unknown>[]).some((w) => matches(d, w, db))) return false;
        break;
      case "$not":
        if (matches(d, v as Record<string, unknown>, db)) return false;
        break;
      case "$id":
        if (Array.isArray(v) ? !v.includes(d.id) : d.id !== v) return false;
        break;
      case "$created":
      case "$updated":
        if (!ops(k === "$created" ? d.created : d.updated, v as Record<string, unknown>)) return false;
        break;
      case "$createdBy":
        break;
      case "$linksTo":
        if (!linksTo(d, String(v))) return false;
        break;
      case "$linkedFrom": {
        const from = db?.docs.get(String(v));
        if (!from || !linksTo(from, d.id)) return false;
        break;
      }
      default: {
        if (k.startsWith("$")) throw new BusError("bad_request", `unknown filter operator ${k}`);
        const value = getPath(d.data, k);
        if (v !== null && typeof v === "object" && !Array.isArray(v)) {
          if (!ops(value, v as Record<string, unknown>)) return false;
        } else if (!same(value, v)) return false;
      }
    }
  }
  return true;
}

function ops(value: unknown, o: Record<string, unknown>): boolean {
  for (const [op, arg] of Object.entries(o)) {
    const ok = (() => {
      switch (op) {
        case "$eq":
          return same(value, arg);
        case "$ne":
          return !same(value, arg);
        case "$gt":
          return typeof value === typeof arg && (value as number) > (arg as number);
        case "$gte":
          return typeof value === typeof arg && (value as number) >= (arg as number);
        case "$lt":
          return typeof value === typeof arg && (value as number) < (arg as number);
        case "$lte":
          return typeof value === typeof arg && (value as number) <= (arg as number);
        case "$in":
          return (arg as unknown[]).some((a) => same(value, a));
        case "$nin":
          return !(arg as unknown[]).some((a) => same(value, a));
        case "$exists":
          return (value !== undefined && value !== null) === arg;
        case "$contains":
          return Array.isArray(value) && value.some((v) => same(v, arg));
        case "$link":
          return linksToValue(value, String(arg));
        default:
          throw new BusError("bad_request", `unknown operator ${op}`);
      }
    })();
    if (!ok) return false;
  }
  return true;
}

function linksToValue(value: unknown, id: string): boolean {
  const out = new Set<string>();
  linksIn(value, out);
  return out.has(id);
}

/** Order as dbd does: nulls first ascending, ties by creation, the way of the last key. */
function sorted(docs: Doc[], orderBy: [string, "asc" | "desc"][]): Doc[] {
  const key = (d: Doc, field: string): unknown =>
    field === "$updated" ? d.updated : field === "$created" ? d.created : getPath(d.data, field);
  const rank = (v: unknown) => (v === undefined || v === null ? 0 : typeof v === "boolean" ? 1 : typeof v === "number" ? 2 : typeof v === "string" ? 3 : 4);
  return [...docs].sort((a, b) => {
    for (const [field, dir] of orderBy) {
      const x = key(a, field);
      const y = key(b, field);
      let c = rank(x) - rank(y);
      if (c === 0 && x !== y && rank(x) > 0 && rank(x) < 4) c = (x as number) < (y as number) ? -1 : 1;
      if (c !== 0) return dir === "desc" ? -c : c;
    }
    const c = a.created - b.created || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
    return orderBy.at(-1)?.[1] === "desc" ? -c : c;
  });
}

function project(d: Doc, fields: string[] | undefined): Doc {
  const copy = structuredClone(d);
  if (!fields || fields.length === 0) return copy;
  copy.data = Object.fromEntries(fields.filter((f) => f in copy.data).map((f) => [f, copy.data[f]]));
  return copy;
}
