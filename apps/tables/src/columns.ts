// What a table shows: the fields a type has, the columns chosen from them and
// computed by formulas, and each cell's text. Apart from the UI, so it's tested.

import type { Doc, Sort } from "@idealos/sdk";
import { compareValues, FormulaError, parseFormula, textOf, type Formula, type Value } from "./formula.ts";

/** What a field holds, which is how its cells look and are edited. `other` is
 * an object, a link or a list of those: shown in brief. */
export type Kind = "text" | "number" | "flag" | "list" | "time" | "other";

/** A field a column can show. */
export interface Field {
  /** Where it is in a document (`title`, `from.name`), or `$updated`, `$created`. */
  path: string;
  kind: Kind;
  /** A whole number. */
  whole?: boolean;
  /** The only values it takes, if its schema lists them. */
  options?: string[];
  /** Every document has it: it can't be emptied. */
  required?: boolean;
}

/** A column: a field's, or one computed by a formula under a title of its own. */
export type Column = { field: string; width?: number } | { title: string; formula: string; width?: number };

/** How a table is laid out: what a smart list's `table` keeps. */
export interface Layout {
  columns: Column[];
  sort?: Sort;
}

/** When a document last changed and was made: every type has them. */
export const TIMES: readonly Field[] = [
  { path: "$updated", kind: "time" },
  { path: "$created", kind: "time" },
];

/** The most columns a table has, and how many it starts with. */
export const MAX_COLUMNS = 30;
const FIRST_COLUMNS = 5;
/** Fields that name a document, shown first. */
const NAMES = ["name", "title", "subject", "caption", "label", "key"];
/** Whole bodies, and what services keep for themselves: offered, but not shown at first. */
const NOT_FIRST = new Set(["body", "text", "html", "summary", "etag", "resourceName", "pending", "deleted", "syncError", "url", "link"]);

type Schema = Record<string, unknown>;
const object = (v: unknown): Schema => (typeof v === "object" && v !== null && !Array.isArray(v) ? (v as Schema) : {});

function fieldOf(path: string, given: unknown, required: boolean): Field | null {
  const p = object(given);
  if (p["x-kind"] === "blob") return null;
  const field: Field = { path, kind: "other" };
  if (required) field.required = true;
  const options = Array.isArray(p.enum) ? p.enum.filter((v): v is string => typeof v === "string") : [];
  if (p.type === "string" || options.length > 0) field.kind = "text";
  else if (p.type === "boolean") field.kind = "flag";
  else if (p.type === "integer" || p.type === "number") {
    // Schemas say which numbers are times in words.
    field.kind = /since the unix epoch/i.test(String(p.description ?? "")) ? "time" : "number";
    if (p.type === "integer") field.whole = true;
  } else if (p.type === "array" && object(p.items).type === "string") field.kind = "list";
  if (options.length > 0) field.options = options;
  return field;
}

/** The fields a type's schema gives it, and one level into its objects. */
function schemaFields(schema: unknown): Field[] {
  const s = object(schema);
  const needed = new Set(Array.isArray(s.required) ? s.required : []);
  return Object.entries(object(s.properties)).flatMap(([name, p]) => {
    const inner = Object.entries(object(object(p).properties));
    if (inner.length > 0) return inner.flatMap(([k, q]) => fieldOf(`${name}.${k}`, q, false) ?? []);
    return fieldOf(name, p, needed.has(name)) ?? [];
  });
}

const isText = (v: unknown) => typeof v === "string";

/** The kind of a value in a document. */
export function kindOf(v: unknown): Kind {
  if (typeof v === "string") return "text";
  if (typeof v === "number") return "number";
  if (typeof v === "boolean") return "flag";
  return Array.isArray(v) && v.every(isText) ? "list" : "other";
}

/** The fields seen in documents of a type with no schema, most used first. One
 * whose values are of several kinds is `other`: there's no telling what to write. */
function seenFields(docs: readonly Doc[]): Field[] {
  const seen = new Map<string, { kinds: Set<Kind>; count: number }>();
  for (const d of docs) {
    for (const [k, v] of Object.entries(d.data)) {
      if (v === null || "$blob" in object(v)) continue;
      const at = seen.get(k) ?? { kinds: new Set<Kind>(), count: 0 };
      at.kinds.add(kindOf(v));
      at.count++;
      seen.set(k, at);
    }
  }
  return [...seen]
    .sort((a, b) => b[1].count - a[1].count)
    .map(([path, { kinds }]) => ({ path, kind: kinds.size === 1 ? [...kinds][0]! : "other" }));
}

/** The fields a type's columns can show: those that name a document, then the
 * rest as its schema lists them (or as `sample` has them), then the times. */
export function fieldsOf(schema: unknown, sample: readonly Doc[]): Field[] {
  const fields = schema ? schemaFields(schema) : seenFields(sample);
  const place = (f: Field) => (NAMES.includes(f.path) ? NAMES.indexOf(f.path) : NAMES.length);
  return [...fields.sort((a, b) => place(a) - place(b)), ...TIMES];
}

/** The columns a type is first shown with. */
export function firstColumns(fields: readonly Field[]): Column[] {
  const plain = fields.filter((f) => f.kind !== "other" && !f.path.startsWith("$") && !f.path.includes(".") && !NOT_FIRST.has(f.path));
  return [...plain.slice(0, FIRST_COLUMNS), TIMES[0]!].map((f) => ({ field: f.path }));
}

/** `columns` with `column` added last, but before the times a table ends with, so it's in sight. */
export function withColumn(columns: readonly Column[], column: Column): Column[] {
  let at = columns.length;
  while (at > 0 && columnKey(columns[at - 1]!).startsWith("$")) at--;
  return [...columns.slice(0, at), column, ...columns.slice(at)];
}

/** What names a column among a table's: no two have the same. */
export const columnKey = (c: Column): string => ("field" in c ? c.field : `=${c.title}`);

/** A field's name as a column's title: `playCount` is "Play count". */
export function fieldTitle(path: string): string {
  if (path === "$updated") return "Changed";
  if (path === "$created") return "Added";
  const words = path.replace(/\./g, " ").replace(/([a-z])([A-Z])/g, "$1 $2").replace(/[_-]+/g, " ").toLowerCase();
  return words.charAt(0).toUpperCase() + words.slice(1);
}

export const columnTitle = (c: Column): string => ("field" in c ? fieldTitle(c.field) : c.title);

/** A layout in a stored value, leaving out columns that don't make sense. None if no column does. */
export function layoutFrom(v: unknown): Layout | null {
  const stored = object(v);
  const columns: Column[] = [];
  const keys = new Set<string>();
  for (const item of Array.isArray(stored.columns) ? stored.columns : []) {
    const c = object(item);
    const width = typeof c.width === "number" && c.width >= 24 && c.width <= 4000 ? { width: c.width } : {};
    let column: Column;
    if (typeof c.field === "string" && c.field) column = { field: c.field, ...width };
    else if (typeof c.title === "string" && c.title.trim() && typeof c.formula === "string") column = { title: c.title, formula: c.formula, ...width };
    else continue;
    if (keys.has(columnKey(column)) || columns.length === MAX_COLUMNS) continue;
    keys.add(columnKey(column));
    columns.push(column);
  }
  if (columns.length === 0) return null;
  const sort = object(stored.sort);
  if (typeof sort.key !== "string" || !keys.has(sort.key)) return { columns };
  return { columns, sort: { key: sort.key, dir: sort.dir === "desc" ? "desc" : "asc" } };
}

/** The value at `path` in a document. */
export function valueAt(d: Doc, path: string): unknown {
  if (path === "$updated") return d.updated;
  if (path === "$created") return d.created;
  let v: unknown = d.data;
  for (const part of path.split(".")) v = object(v)[part];
  return v;
}

/** A computed cell: its value, or why there's none. */
export type Computed = { value: Value } | { problem: string };

/** What works out a column's cells: a formula that can't be read says so in each. */
export function computer(formula: string): (d: Doc, now: number) => Computed {
  let read: Formula;
  try {
    read = parseFormula(formula);
  } catch (e) {
    if (!(e instanceof FormulaError)) throw e;
    const problem = e.message;
    return () => ({ problem });
  }
  return (d, now) => {
    try {
      return { value: read.value((path) => valueAt(d, path), now) };
    } catch (e) {
      if (!(e instanceof FormulaError)) throw e;
      return { problem: e.message };
    }
  };
}

/** The top-level fields a query must ask for to fill `columns`. A query for no
 * fields gives whole documents, so with none to ask for it's a field nothing has. */
export function neededFields(columns: readonly Column[]): string[] {
  const paths = columns.flatMap((c) => {
    if ("field" in c) return [c.field];
    try {
      return parseFormula(c.formula).fields;
    } catch {
      return [];
    }
  });
  const tops = new Set(paths.filter((p) => !p.startsWith("$")).map((p) => p.split(".")[0]!));
  return tops.size > 0 ? [...tops].sort() : ["_none"];
}

/** `docs` in order of a computed column, which the database can't sort by.
 * Rows alike stay as they were; those with a problem go last either way. */
export function sortComputed(docs: readonly Doc[], cell: (d: Doc) => Computed, dir: Sort["dir"]): Doc[] {
  const flip = dir === "desc" ? -1 : 1;
  const rows = docs.map((d) => ({ d, c: cell(d) }));
  rows.sort((a, b) => {
    if ("problem" in a.c || "problem" in b.c) return Number("problem" in a.c) - Number("problem" in b.c);
    return flip * compareValues(a.c.value, b.c.value);
  });
  return rows.map((r) => r.d);
}

/** The most characters of a cell's text: what's past it wouldn't fit anyway. */
const MAX_TEXT = 200;

/** A field's cell as text. `time` writes a time. */
export function cellText(v: unknown, kind: Kind, time: (ms: number) => string): string {
  if (v === undefined || v === null) return "";
  if (kind === "time" && typeof v === "number") return time(v);
  if (typeof v === "string") return v.slice(0, MAX_TEXT).replace(/\s+/g, " ");
  if (typeof v === "number") return textOf(v);
  if (typeof v === "boolean") return v ? "Yes" : "No";
  if (Array.isArray(v)) return v.every(isText) ? v.join(", ").slice(0, MAX_TEXT) : `${v.length} ${v.length === 1 ? "item" : "items"}`;
  const o = object(v);
  if ("$link" in o) return "Link";
  if ("$blob" in o) return "File";
  return JSON.stringify(v).slice(0, MAX_TEXT);
}

/** A computed cell as text. */
export function computedText(c: Computed): string {
  if ("problem" in c) return c.problem;
  return typeof c.value === "boolean" ? (c.value ? "Yes" : "No") : textOf(c.value).slice(0, MAX_TEXT);
}
