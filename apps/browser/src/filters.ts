// The Database app's filters, saved queries and tags, worked out apart from the
// UI so they can be tested.

/** How a filter row compares a field with its value. `has` is membership of a
 * list of text, such as a tag in `tags`: its value is always text. */
export type Op = "=" | "≠" | ">" | "<" | "contains" | "has" | "exists";
export const OPS: Op[] = ["=", "≠", ">", "<", "contains", "has", "exists"];

export interface Filter {
  field: string;
  op: Op;
  value: string;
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

/** The query language's form of a filter row. */
export function condition(f: Filter): Record<string, unknown> {
  const v = parseValue(f.value);
  switch (f.op) {
    case "=":
      return { [f.field]: v };
    case "≠":
      return { [f.field]: { $ne: v } };
    case ">":
      return { [f.field]: { $gt: v } };
    case "<":
      return { [f.field]: { $lt: v } };
    case "contains":
      return { [f.field]: { $contains: v } };
    case "has":
      return { [f.field]: { $contains: f.value.trim() } };
    case "exists":
      return { [f.field]: { $exists: v !== false } };
  }
}

/** A filter row as the app shows it: `tags has travel`. */
export function filterText(f: Filter): string {
  return f.op === "exists" ? `${f.field} exists` : `${f.field} ${f.op} ${f.value}`;
}

/** The field tags are kept in, on every type that has them. */
export const TAGS = "tags";

/** The filter that picks documents tagged `tag`. */
export function tagFilter(tag: string): Filter {
  return { field: TAGS, op: "has", value: tag };
}

/** Whether `filters` already pick documents tagged `tag`. */
export function hasTag(filters: readonly Filter[], tag: string): boolean {
  return filters.some((f) => f.field === TAGS && f.op === "has" && f.value === tag);
}

/** `filters` with the tag filter for `tag` added, or taken away if it's there. */
export function toggleTag(filters: readonly Filter[], tag: string): Filter[] {
  return hasTag(filters, tag) ? filters.filter((f) => !(f.field === TAGS && f.op === "has" && f.value === tag)) : [...filters, tagFilter(tag)];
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
  return [...counts].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]));
}

/** A query kept in the sidebar: the type picked, the words searched for and
 * the filters, under a name. */
export interface SavedQuery {
  name: string;
  type: string | null;
  search: string;
  filters: Filter[];
}

/** The Setting the saved queries are kept in. */
export const QUERIES_KEY = "org.idealos.browser.queries";

function isFilter(v: unknown): v is Filter {
  if (typeof v !== "object" || v === null) return false;
  const f = v as Record<string, unknown>;
  return typeof f.field === "string" && typeof f.value === "string" && OPS.includes(f.op as Op);
}

/** The saved queries in a stored value, leaving out any that don't make sense. */
export function queriesFrom(v: unknown): SavedQuery[] {
  if (!Array.isArray(v)) return [];
  const out: SavedQuery[] = [];
  for (const item of v) {
    if (typeof item !== "object" || item === null) continue;
    const q = item as Record<string, unknown>;
    if (typeof q.name !== "string" || !q.name.trim()) continue;
    if (out.some((o) => o.name === q.name)) continue;
    out.push({
      name: q.name,
      type: typeof q.type === "string" ? q.type : null,
      search: typeof q.search === "string" ? q.search : "",
      filters: Array.isArray(q.filters) ? q.filters.filter(isFilter) : [],
    });
  }
  return out;
}

/** `list` with `q` in it: in place of one of the same name, or added at the end. */
export function withQuery(list: readonly SavedQuery[], q: SavedQuery): SavedQuery[] {
  const i = list.findIndex((o) => o.name === q.name);
  return i < 0 ? [...list, q] : list.map((o, j) => (j === i ? q : o));
}

/** `list` without the query named `name`. */
export function withoutQuery(list: readonly SavedQuery[], name: string): SavedQuery[] {
  return list.filter((o) => o.name !== name);
}

/** What a saved query looks for, in a few words: `Document, "lisbon", tags has travel`. */
export function queryText(q: SavedQuery): string {
  const parts = [q.type ?? "every type"];
  if (q.search.trim()) parts.push(`"${q.search.trim()}"`);
  parts.push(...q.filters.map(filterText));
  return parts.join(", ");
}

/** A name for a new saved query: what it looks for, short. */
export function suggestedName(type: string | null, search: string, filters: readonly Filter[]): string {
  const words = search.trim();
  const tags = filters.filter((f) => f.field === TAGS && f.op === "has").map((f) => `#${f.value}`);
  const name = [words ? `"${words}"` : "", ...tags].filter(Boolean).join(" ");
  if (name) return type ? `${type} ${name}` : name;
  return type ?? "Everything";
}
