// Smart lists: saved queries, made of clauses joined by and and or. Database and
// Tables show and edit the same ones, kept in one Setting. Their clauses and tags
// are worked out here, apart from the UI, so they can be tested.

/** How a clause compares a field with its value. `has` is membership of a
 * list of text, such as a tag in `tags`: its value is always text. */
export type Op = "=" | "≠" | ">" | "<" | "contains" | "has" | "exists";
export const OPS: Op[] = ["=", "≠", ">", "<", "contains", "has", "exists"];

/** How a clause joins the one before it. `and` binds tighter than `or`, as in
 * most query languages: `a and b or c` is `(a and b) or c`. */
export type Join = "and" | "or";
export const JOINS: Join[] = ["and", "or"];

/** One clause of a query: `tags has travel`. The first clause's `join` is
 * ignored. */
export interface Filter {
  field: string;
  op: Op;
  value: string;
  join?: Join;
}

/** Typed text as a JSON value: a number, true, false or null if it reads as one. */
export function parseValue(text: string): unknown {
  const t = text.trim();
  if (t === "true") return true;
  if (t === "false") return false;
  if (t === "null") return null;
  if (t !== "" && !Number.isNaN(Number(t))) return Number(t);
  return text;
}

/** The query language's form of a clause. */
export function condition(f: Filter): Record<string, unknown> {
  const field = f.field.trim();
  const v = parseValue(f.value);
  switch (f.op) {
    case "=":
      return { [field]: v };
    case "≠":
      return { [field]: { $ne: v } };
    case ">":
      return { [field]: { $gt: v } };
    case "<":
      return { [field]: { $lt: v } };
    case "contains":
      return { [field]: { $contains: v } };
    case "has":
      return { [field]: { $contains: f.value.trim() } };
    case "exists":
      return { [field]: { $exists: v !== false } };
  }
}

/** Whether a clause is filled in enough to look with: it names a field, and,
 * unless it only asks that the field be there, has a value. */
export function complete(f: Filter): boolean {
  return f.field.trim() !== "" && (f.op === "exists" || f.value.trim() !== "");
}

/** The complete clauses, in groups joined by `or`; each group's clauses are
 * joined by `and`. */
export function groups(filters: readonly Filter[]): Filter[][] {
  const out: Filter[][] = [];
  for (const f of filters.filter(complete)) {
    if (out.length === 0 || f.join === "or") out.push([f]);
    else out[out.length - 1].push(f);
  }
  return out;
}

/** The `where` of a query for groups of clauses: empty for none. */
export function whereOf(gs: readonly (readonly Filter[])[]): Record<string, unknown> {
  const and = (g: readonly Filter[]) => (g.length === 1 ? condition(g[0]) : { $and: g.map(condition) });
  if (gs.length === 0) return {};
  if (gs.length === 1) return and(gs[0]);
  return { $or: gs.map(and) };
}

/** The `where` of a query for `filters`, skipping those not filled in. */
export function where(filters: readonly Filter[]): Record<string, unknown> {
  return whereOf(groups(filters));
}

/** A clause as the app shows it: `tags has travel`. */
export function filterText(f: Filter): string {
  return f.op === "exists" ? `${f.field} exists` : `${f.field} ${f.op} ${f.value}`;
}

/** Clauses as words: `(tags has travel and pages > 2) or author = Rosa`. */
export function clausesText(filters: readonly Filter[]): string {
  const gs = groups(filters);
  const text = (g: readonly Filter[]) => g.map(filterText).join(" and ");
  if (gs.length <= 1) return gs.length === 0 ? "" : text(gs[0]);
  return gs.map((g) => (g.length > 1 ? `(${text(g)})` : text(g))).join(" or ");
}

/** The top-level field a clause looks at: `pageSize` for `pageSize.width`. */
export function topField(field: string): string {
  return field.trim().split(".")[0];
}

/** What to ask of each type when a query looks in every type: for each type
 * whose fields (from its schema) include every field of at least one group,
 * the `where` of those groups. A type that lacks a field a group needs can't
 * match that group, so it isn't asked: a query on `type` (a file's MIME type)
 * goes only to the types that have one. No complete clauses asks nothing. */
export function plan(
  filters: readonly Filter[],
  types: readonly string[],
  fieldsOf: (type: string) => ReadonlySet<string> | undefined,
): { type: string; where: Record<string, unknown> }[] {
  const gs = groups(filters);
  if (gs.length === 0) return [];
  const out: { type: string; where: Record<string, unknown> }[] = [];
  for (const type of types) {
    const fields = fieldsOf(type);
    if (!fields) continue;
    const kept = gs.filter((g) => g.every((f) => fields.has(topField(f.field))));
    if (kept.length > 0) out.push({ type, where: whereOf(kept) });
  }
  return out;
}

/** The field tags are kept in, on every type that has them. */
export const TAGS = "tags";

/** The clause that picks documents tagged `tag`. */
export function tagFilter(tag: string): Filter {
  return { field: TAGS, op: "has", value: tag };
}

const isTag = (f: Filter, tag: string) => f.field === TAGS && f.op === "has" && f.value === tag;

/** Whether `filters` already pick documents tagged `tag`. */
export function hasTag(filters: readonly Filter[], tag: string): boolean {
  return filters.some((f) => isTag(f, tag));
}

/** `filters` with the clause for `tag` added (with `and`), or taken away if it's
 * there. */
export function toggleTag(filters: readonly Filter[], tag: string): Filter[] {
  if (!hasTag(filters, tag)) return [...filters, { ...tagFilter(tag), join: "and" }];
  const out = filters.filter((f) => !isTag(f, tag));
  // What was second may be first now: its join means nothing there.
  return out.map((f, i) => (i === 0 && f.join ? { field: f.field, op: f.op, value: f.value } : f));
}

/** Every tag of `docs` (their `tags` lists) and how many documents have it,
 * most used first, then by name. */
export function tagCounts(docs: readonly { data: Record<string, unknown> }[]): [string, number][] {
  const counts = new Map<string, number>();
  for (const d of docs) {
    const tags = d.data[TAGS];
    if (!Array.isArray(tags)) continue;
    for (const t of new Set(tags)) {
      if (typeof t === "string" && t.trim()) counts.set(t, (counts.get(t) ?? 0) + 1);
    }
  }
  return sorted(counts);
}

const sorted = (counts: Map<string, number>): [string, number][] => [...counts].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]));

/** Each value of `field` in `docs` (each item of a list), as text, and how
 * many documents have it: most used first, then by text. Objects are left out;
 * so is blank text. */
export function valueCounts(docs: readonly { data: Record<string, unknown> }[], field: string): [string, number][] {
  const counts = new Map<string, number>();
  for (const d of docs) {
    const v = d.data[field];
    const items = new Set<string>();
    for (const item of Array.isArray(v) ? v : [v]) {
      if (typeof item === "string" && item.trim()) items.add(item);
      else if (typeof item === "number" || typeof item === "boolean") items.add(String(item));
    }
    for (const t of items) counts.set(t, (counts.get(t) ?? 0) + 1);
  }
  return sorted(counts);
}

/** A smart list: the type it looks in (null for every type) and its clauses,
 * under a name. */
export interface SavedQuery {
  name: string;
  type: string | null;
  filters: Filter[];
  /** How Tables shows it (its columns and order), as Tables stores it. Other
   * apps keep it as it is. */
  table?: Record<string, unknown>;
}

/** The Setting the smart lists are kept in. */
export const QUERIES_KEY = "org.moxon-os.browser.queries";

function filterFrom(v: unknown, first: boolean): Filter | null {
  if (typeof v !== "object" || v === null) return null;
  const f = v as Record<string, unknown>;
  if (typeof f.field !== "string" || typeof f.value !== "string" || !OPS.includes(f.op as Op)) return null;
  const out: Filter = { field: f.field, op: f.op as Op, value: f.value };
  if (!first) out.join = f.join === "or" ? "or" : "and";
  return out;
}

/** The smart lists in a stored value, leaving out any that don't make sense.
 * Clauses kept before there was `or` (no `join`) are joined by `and`. Words
 * searched for (`search`, from before smart lists) are left behind. */
export function queriesFrom(v: unknown): SavedQuery[] {
  if (!Array.isArray(v)) return [];
  const out: SavedQuery[] = [];
  for (const item of v) {
    if (typeof item !== "object" || item === null) continue;
    const q = item as Record<string, unknown>;
    if (typeof q.name !== "string" || !q.name.trim()) continue;
    if (out.some((o) => o.name === q.name)) continue;
    const filters: Filter[] = [];
    for (const f of Array.isArray(q.filters) ? q.filters : []) {
      const parsed = filterFrom(f, filters.length === 0);
      if (parsed) filters.push(parsed);
    }
    const list: SavedQuery = { name: q.name, type: typeof q.type === "string" ? q.type : null, filters };
    if (typeof q.table === "object" && q.table !== null && !Array.isArray(q.table)) list.table = q.table as Record<string, unknown>;
    out.push(list);
  }
  return out;
}

/** `list` with `q` in it: in place of `replacing` (its old name, when it's
 * renamed) or of one of the same name, or added at the end. Another of `q`'s
 * name is dropped, so names stay unique. A `q` that says nothing of its table
 * keeps the one it had, while it's still of the same type. */
export function withQuery(list: readonly SavedQuery[], given: SavedQuery, replacing: string = given.name): SavedQuery[] {
  const i = list.findIndex((o) => o.name === replacing);
  const old = list[i];
  const q = !given.table && old?.table && old.type === given.type ? { ...given, table: old.table } : given;
  if (i < 0) return [...list.filter((o) => o.name !== q.name), q];
  return list.flatMap((o, j) => (j === i ? [q] : o.name === q.name ? [] : [o]));
}

/** `list` without the query named `name`. */
export function withoutQuery(list: readonly SavedQuery[], name: string): SavedQuery[] {
  return list.filter((o) => o.name !== name);
}

/** What a smart list looks for, in a few words: `Document where tags has travel`. */
export function queryText(q: { type: string | null; filters: readonly Filter[] }): string {
  const clauses = clausesText(q.filters);
  return `${q.type ?? "every type"}${clauses ? ` where ${clauses}` : ""}`;
}

/** A name for a new smart list: what it looks for, short. */
export function suggestedName(type: string | null, filters: readonly Filter[]): string {
  const tags = filters.filter((f) => f.field === TAGS && f.op === "has" && f.value.trim()).map((f) => `#${f.value.trim()}`);
  if (tags.length > 0) return type ? `${type} ${tags.join(" ")}` : tags.join(" ");
  const first = groups(filters)[0]?.[0];
  if (first) return type ? `${type} ${filterText(first)}` : filterText(first);
  return type ?? "New smart list";
}
