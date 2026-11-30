// A document's fields as a tree: objects and arrays open and close, and the
// rows showing are worked out here, apart from the UI, so they can be tested.

/** What a row shows: an object or array (which opens), one value, a field of
 * pictures (shown as pictures), or how many more of a long array's items
 * there are. */
export type Kind = "object" | "array" | "value" | "pictures" | "more";

export interface TreeRow {
  /** Where it is: the keys and indexes down to it, as JSON (a stable key). */
  path: string;
  depth: number;
  /** Its field name or index; for a "more" row, empty. */
  key: string;
  kind: Kind;
  value: unknown;
  /** An object or array: whether its contents show. */
  open: boolean;
  /** An object's fields or an array's items; for a "more" row, how many more. */
  size: number;
}

/** The most items of one array shown; the rest are counted. */
export const MAX_ITEMS = 200;

/** Whether `v` is a link or a blob reference, shown as one value. */
function isReference(v: object): boolean {
  const keys = Object.keys(v);
  return keys.length === 1 && (keys[0] === "$link" || keys[0] === "$blob");
}

function kindOf(v: unknown): "object" | "array" | "value" {
  if (Array.isArray(v)) return "array";
  if (typeof v === "object" && v !== null && !isReference(v)) return "object";
  return "value";
}

/** The paths open to begin with: each field's own object or array, one level. */
export function initiallyOpen(data: Record<string, unknown>): Set<string> {
  return new Set(Object.entries(data).filter(([, v]) => kindOf(v) !== "value").map(([k]) => JSON.stringify([k])));
}

/** `open` with `path` opened if it was closed, or closed if it was open. */
export function toggled(open: ReadonlySet<string>, path: string): Set<string> {
  const next = new Set(open);
  if (!next.delete(path)) next.add(path);
  return next;
}

/** The rows showing for `data`, with the paths in `open` open. A top-level
 * field for which `isPicture` is true is one "pictures" row. */
export function treeRows(data: Record<string, unknown>, open: ReadonlySet<string>, isPicture: (field: string) => boolean): TreeRow[] {
  const rows: TreeRow[] = [];
  const visit = (key: string, value: unknown, path: (string | number)[], depth: number) => {
    const id = JSON.stringify(path);
    if (depth === 0 && isPicture(key)) {
      rows.push({ path: id, depth, key, kind: "pictures", value, open: false, size: 0 });
      return;
    }
    const kind = kindOf(value);
    if (kind === "value") {
      rows.push({ path: id, depth, key, kind, value, open: false, size: 0 });
      return;
    }
    const entries: [string, unknown][] = Array.isArray(value)
      ? value.map((v, i) => [String(i), v])
      : Object.entries(value as Record<string, unknown>);
    const isOpen = open.has(id);
    rows.push({ path: id, depth, key, kind, value, open: isOpen, size: entries.length });
    if (!isOpen) return;
    const shown = kind === "array" ? entries.slice(0, MAX_ITEMS) : entries;
    for (const [k, v] of shown) visit(k, v, [...path, kind === "array" ? Number(k) : k], depth + 1);
    if (shown.length < entries.length) {
      rows.push({ path: JSON.stringify([...path, "…"]), depth: depth + 1, key: "", kind: "more", value: null, open: false, size: entries.length - shown.length });
    }
  };
  for (const [k, v] of Object.entries(data)) visit(k, v, [k], 0);
  return rows;
}

/** A value row's text: text as it is (cut at 300 characters), a link as
 * `→ id`, a blob by the start of its hash, anything else as JSON. */
export function valueText(v: unknown): string {
  if (typeof v === "string") return v.length > 300 ? `${v.slice(0, 300)}…` : v;
  if (typeof v === "object" && v !== null) {
    const r = v as { $link?: unknown; $blob?: unknown };
    if (typeof r.$link === "string") return `→ ${r.$link}`;
    if (typeof r.$blob === "string") return `blob ${r.$blob.slice(0, 12)}…`;
  }
  return JSON.stringify(v) ?? String(v);
}

/** What a closed or open object or array says about itself: `{3}`, `[12]`. */
export function summary(row: Pick<TreeRow, "kind" | "size">): string {
  return row.kind === "array" ? `[${row.size}]` : `{${row.size}}`;
}
