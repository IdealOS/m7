// What the window shows and does: the type or smart list open, its documents (a
// live query, so changes made anywhere show at once), the cell the keyboard is
// on, and edits with their undo.

import {
  batch,
  dateTimeText,
  db,
  effect,
  memo,
  onCleanup,
  opens,
  permissions,
  request,
  signal,
  smartLists,
  stored,
  untrack,
  type Doc,
  type Live,
  type Query,
  type SchemasResult,
  type Sort,
  type TypesResult,
} from "@idealos/sdk";
import { cellText, columnKey, computedText, computer, fieldsOf, firstColumns, layoutFrom, neededFields, sortComputed, valueAt, type Column, type Computed, type Field } from "./columns.ts";
import { changeOf, draftOf, parseCell, reversed, stillApplies, whyNot, writeOf, type Change } from "./edit.ts";

/** The most rows shown. Each is kept in memory, and the Pi has 2 GB. */
export const MAX_ROWS = 2000;
/** The newest documents read whole to see what fields a type with no schema has. */
const SAMPLE = 50;
/** How long after a filter is typed in to look again, in milliseconds. */
const QUERY_DELAY = 250;
/** The most edits kept to undo. */
const MAX_UNDO = 100;

const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e));

/** The cell the keyboard is on: a document, and a column's key. */
export interface Cell {
  doc: string;
  column: string;
}

export type Model = ReturnType<typeof createModel>;

/** The documents of the open type, kept up to date as the query or they change. */
function liveRows(query: () => Query | null, failed: (message: string) => void) {
  const [docs, setDocs] = signal<Doc[]>([]);
  const [loading, setLoading] = signal(false);
  let now: Live | undefined;
  let soon: number | undefined;
  let lastType: string | undefined;
  const asked = memo(() => JSON.stringify(query()));
  const follow = (q: Query) => {
    const old = now;
    const next = db.live(q);
    now = next;
    old?.close();
    // The old rows stay until the new have come, so sorting doesn't blink.
    effect(() => {
      if (next.ready() && now === next) {
        const found = next();
        untrack(() => batch(() => (setDocs(found), setLoading(false))));
      }
      const e = next.error();
      if (e && now === next) untrack(() => (setLoading(false), failed(e.message)));
    });
  };
  effect(() => {
    const q = JSON.parse(asked()) as Query | null;
    if (soon !== undefined) clearTimeout(soon);
    if (!q) return;
    // Another type's rows aren't these: gone at once, and asked for at once.
    const fresh = q.type !== lastType;
    lastType = q.type;
    untrack(() => {
      if (fresh) batch(() => (setDocs([]), setLoading(true)));
    });
    soon = setTimeout(() => follow(q), fresh ? 0 : QUERY_DELAY);
  });
  onCleanup(() => {
    if (soon !== undefined) clearTimeout(soon);
    now?.close();
  });
  return { docs, loading };
}

/** Edits: writing them, once the user has let this app change the type, and undoing them. */
function editor(say: (message: string) => void) {
  const [undos, setUndos] = signal<Change[]>([]);
  const [redos, setRedos] = signal<Change[]>([]);
  // One write at a time, in the order they were asked for.
  let writing: Promise<unknown> = Promise.resolve();
  const inTurn = (work: () => Promise<void>) => (writing = writing.then(work).catch((e: unknown) => say(errorText(e))));

  const write = async (c: Change): Promise<boolean> => {
    // Asked the first time a type is edited; after that it's granted already.
    const allowed = await permissions.request([{ type: c.type, access: ["write"] }], `to change ${c.type} documents as you edit them in a table`);
    if (!allowed) say(`Tables wasn't allowed to change ${c.type} documents.`);
    else await db.update(c.doc, writeOf(c));
    return allowed;
  };
  const make = (c: Change) =>
    inTurn(async () => {
      if (!(await write(c))) return;
      batch(() => (setUndos([...untrack(undos), c].slice(-MAX_UNDO)), setRedos([]), say("")));
    });
  /** Take the last of `from` back, and put it on `to`. */
  const step = (from: () => Change[], setFrom: (c: Change[]) => void, to: () => Change[], setTo: (c: Change[]) => void) =>
    inTurn(async () => {
      const c = untrack(from).at(-1);
      if (!c) return;
      const back = reversed(c);
      const rest = untrack(from).slice(0, -1);
      if (!stillApplies(back, await db.get(c.doc))) {
        setFrom(rest);
        return say("That was changed again since, so it's left as it is.");
      }
      if (await write(back)) batch(() => (setFrom(rest), setTo([...untrack(to), back]), say("")));
    });
  return {
    make,
    canUndo: () => undos().length > 0,
    canRedo: () => redos().length > 0,
    undo: () => void step(undos, setUndos, redos, setRedos),
    redo: () => void step(redos, setRedos, undos, setUndos),
  };
}

export function createModel() {
  const [types, setTypes] = signal<[string, number][]>([]);
  const [schemas, setSchemas] = signal<Record<string, unknown> | null>(null);
  const [type, setType] = signal<string | null>(null);
  const [listName, setListName] = signal<string | null>(null);
  const [name, setName] = signal("");
  const [filters, setFilters] = signal<smartLists.Filter[]>([]);
  const [fields, setFields] = signal<Field[]>([]);
  const [columns, setColumns] = signal<Column[]>([]);
  const [sort, setSort] = signal<Sort | undefined>(undefined);
  const [message, setMessage] = signal("");
  const [cell, setCell] = signal<Cell | null>(null);
  const [draft, setDraft] = signal<string | null>(null);
  const saved = stored(smartLists.QUERIES_KEY, smartLists.queriesFrom);
  const edits = editor(setMessage);

  const loadTypes = () =>
    request<TypesResult>("db", "types", null).then(
      (t) => setTypes(Object.entries(t.types).sort((a, b) => a[0].localeCompare(b[0]))),
      (e: unknown) => setMessage(errorText(e)),
    );
  void loadTypes();
  request<SchemasResult>("db", "schemas", null).then(
    (s) => setSchemas(s.schemas),
    (e: unknown) => batch(() => (setSchemas({}), setMessage(errorText(e)))),
  );

  // The rows. The database sorts by a field; a computed column is sorted here.
  const sortColumn = () => columns().find((c) => columnKey(c) === sort()?.key);
  const rows = liveRows((): Query | null => {
    const t = type();
    if (!t || columns().length === 0) return null;
    const by = sortColumn();
    const orderBy: [string, "asc" | "desc"][] = by && "field" in by ? [[by.field, sort()!.dir]] : [["$created", "desc"]];
    return { type: t, where: smartLists.where(filters()), fields: neededFields(columns()), orderBy, limit: MAX_ROWS };
  }, setMessage);
  const computers = memo(() => new Map(columns().flatMap((c) => ("formula" in c ? [[columnKey(c), computer(c.formula)] as const] : []))));
  const computed = (d: Doc, key: string): Computed => computers().get(key)?.(d, Date.now()) ?? { value: null };
  const docs = memo(() => {
    const by = sortColumn();
    return by && "formula" in by ? sortComputed(rows.docs(), (d) => computed(d, columnKey(by)), sort()!.dir) : rows.docs();
  });
  const places = memo(() => new Map(docs().map((d, i) => [d.id, i])));

  const fieldAt = (path: string): Field => fields().find((f) => f.path === path) ?? { path, kind: "other" };

  // Each time a type is opened: an answer about an earlier one is dropped.
  let opened = 0;
  const show = async (t: string, list?: smartLists.SavedQuery) => {
    const n = ++opened;
    const schema = untrack(schemas)?.[t];
    let sample: Doc[] = [];
    if (!schema) {
      sample = await db.query({ type: t, orderBy: [["$updated", "desc"]], limit: SAMPLE }).catch((e: unknown) => (setMessage(errorText(e)), []));
      if (n !== opened) return;
    }
    batch(() => {
      const known = fieldsOf(schema, sample);
      const layout = layoutFrom(list?.table);
      setFields(known);
      setColumns(layout?.columns ?? firstColumns(known));
      setSort(layout?.sort);
      setType(t);
      setListName(list?.name ?? null);
      setName(list?.name ?? "");
      setFilters(list?.filters.map((f) => ({ ...f })) ?? []);
      setCell(null);
      setDraft(null);
      setMessage("");
    });
  };

  const save = () => {
    const t = type();
    if (!t) return;
    const n = name().trim() || smartLists.suggestedName(t, filters());
    const table = { columns: columns(), ...(sort() ? { sort: sort() } : {}) };
    saved.save(smartLists.withQuery(saved.value(), { name: n, type: t, filters: filters().filter(smartLists.complete), table }, listName() ?? n));
    batch(() => (setName(n), setListName(n), setMessage(`Saved as "${n}". It's in Database too.`)));
  };
  const removeList = () => {
    const n = listName();
    if (n === null) return;
    saved.save(smartLists.withoutQuery(saved.value(), n));
    batch(() => (setListName(null), setName("")));
  };

  const current = () => {
    const at = cell();
    const row = at ? places().get(at.doc) : undefined;
    const column = at ? columns().find((c) => columnKey(c) === at.column) : undefined;
    return row === undefined || !column ? null : { row, column, doc: docs()[row]! };
  };
  const place = (row: number, column?: string) => {
    const d = docs()[row];
    const key = column ?? cell()?.column ?? (columns()[0] && columnKey(columns()[0]!));
    if (d && key) setCell({ doc: d.id, column: key });
  };

  /** Change the cell being edited to `text`. False if it can't be that: the text stays, to put right. */
  const commit = (text = draft()): boolean => {
    const at = current();
    if (text === null || !at || !("field" in at.column)) return (setDraft(null), true);
    const field = fieldAt(at.column.field);
    // What was there, typed back as it was, isn't an edit.
    if (text === draftOf(valueAt(at.doc, field.path))) return (setDraft(null), true);
    const parsed = parseCell(text, field);
    if ("problem" in parsed) return (setMessage(parsed.problem), false);
    const change = changeOf(at.doc, field, parsed.value);
    setDraft(null);
    if (change) void edits.make(change);
    return true;
  };
  /** Start editing the cell the keyboard is on, or switch it if it's a yes or no. */
  const edit = () => {
    const at = current();
    if (!at) return;
    if (!("field" in at.column)) return setMessage("This is computed: change its formula in the Columns menu.");
    const field = fieldAt(at.column.field);
    const no = whyNot(at.doc, field);
    if (no) return setMessage(no);
    setMessage("");
    const v = valueAt(at.doc, field.path);
    if (field.kind !== "flag") return setDraft(draftOf(v));
    const change = changeOf(at.doc, field, v !== true);
    if (change) void edits.make(change);
  };

  const text = (d: Doc, c: Column): string =>
    "field" in c ? cellText(valueAt(d, c.field), fieldAt(c.field).kind, (ms) => dateTimeText(ms)) : computedText(computed(d, columnKey(c)));
  const openDoc = () => {
    const at = current();
    if (at) opens.open(at.doc.id).catch((e: unknown) => setMessage(errorText(e)));
  };

  return {
    types, loadTypes, schemas, type, listName, name, setName, filters, setFilters, fields, columns, setColumns, sort, setSort,
    message, setMessage, cell, draft, setDraft, saved, edits, docs, loading: rows.loading, computed, fieldAt, show, save, removeList,
    current, place, commit, edit, text, openDoc,
  };
}
