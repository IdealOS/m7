// A document's fields as the SDK's tree table shows them: objects and arrays
// open and close, worked out here, apart from the UI, so they can be tested.

import type { TreeSource } from "@idealos/sdk";
import { countText } from "../../../sdk/src/count.ts";

/** What a row shows: an object or array (which opens), one value, a field of
 * pictures (shown as pictures, under the tree), or how many more of a long
 * array's items there are. */
export type Kind = "object" | "array" | "value" | "pictures" | "more";

/** A row of the tree: a field, an item of an array, or a "more" note. */
export interface Field {
  /** Where it is: the keys and indexes down to it, as JSON (a stable key). */
  path: string;
  /** Its field name or index; for a "more" row, empty. */
  key: string;
  kind: Kind;
  value: unknown;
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

function field(key: string, value: unknown, path: (string | number)[]): Field {
  const kind = kindOf(value);
  const size = kind === "value" ? 0 : Object.keys(value as object).length;
  return { path: JSON.stringify(path), key, kind, value, size };
}

/** The paths open to begin with: each field's own object or array, one level. */
export function initiallyOpen(data: Record<string, unknown>): string[] {
  return Object.entries(data)
    .filter(([, v]) => kindOf(v) !== "value")
    .map(([k]) => JSON.stringify([k]));
}

/** The tree table's source for `data()`: its fields at the top, objects and
 * arrays opening to their contents. A top-level field for which `isPicture`
 * is true is one "pictures" row (its pictures are shown apart). */
export function documentTree(
  data: () => Record<string, unknown>,
  isPicture: (field: string) => boolean,
): TreeSource<Field> {
  return {
    roots: () =>
      Object.entries(data()).map(([k, v]) =>
        isPicture(k) ? { path: JSON.stringify([k]), key: k, kind: "pictures", value: v, size: 0 } : field(k, v, [k]),
      ),
    key: (f) => f.path,
    hasChildren: (f) => (f.kind === "object" || f.kind === "array") && f.size > 0,
    children: (f) => {
      if (f.kind !== "object" && f.kind !== "array") return [];
      const path = JSON.parse(f.path) as (string | number)[];
      if (f.kind === "array") {
        const items = f.value as unknown[];
        const shown = items.slice(0, MAX_ITEMS).map((v, i) => field(String(i), v, [...path, i]));
        if (items.length > MAX_ITEMS) {
          shown.push({ path: JSON.stringify([...path, "…"]), key: "", kind: "more", value: null, size: items.length - MAX_ITEMS });
        }
        return shown;
      }
      return Object.entries(f.value as Record<string, unknown>).map(([k, v]) => field(k, v, [...path, k]));
    },
  };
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
export function summary(row: Pick<Field, "kind" | "size">): string {
  return row.kind === "array" ? `[${row.size}]` : `{${row.size}}`;
}

/** A row's Value column: a value's text, an object's or array's size, how
 * many pictures, or how many more items. */
export function cellText(f: Field, pictures: number): string {
  switch (f.kind) {
    case "object":
    case "array":
      return summary(f);
    case "pictures":
      return `${countText(pictures, "picture", "pictures")} (below)`;
    case "more":
      return "";
    case "value":
      return valueText(f.value);
  }
}

/** A row's Type column: a value's JSON type, or what the row is. */
export function typeText(f: Field): string {
  if (f.kind === "pictures") return "pictures";
  if (f.kind === "more") return "";
  if (f.kind !== "value") return f.kind;
  const v = f.value;
  if (v === null) return "null";
  if (typeof v === "object") return "$link" in v ? "link" : "blob";
  return typeof v;
}
