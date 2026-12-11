// What the Data tab shows, apart from drawing it: a document's line in the list,
// its fields as a tree, and the inspected app's grants in a line.

import type { Doc, Grant } from "@idealos/sdk";
import { countText } from "../../../sdk/src/count.ts";

/** Most documents the list follows, newest change first. */
export const MAX_DOCS = 100;

/** Most characters of a field's value shown in its row; past it, it's cut. */
export const MAX_VALUE = 300;

/** Fields that name a document, tried in order for its line in the list. */
const NAMING = ["title", "name", "subject", "key", "label", "text", "body"];

/** A document's line: a naming field's text, or else its first string field, or its id. */
export function summary(doc: Doc): string {
  const text = (v: unknown) => (typeof v === "string" && v.trim() !== "" ? v.trim().split("\n")[0] : undefined);
  for (const key of NAMING) {
    const t = text(doc.data[key]);
    if (t !== undefined) return t;
  }
  for (const v of Object.values(doc.data)) {
    const t = text(v);
    if (t !== undefined) return t;
  }
  return doc.id;
}

/** A value in a document, as a row of its tree: where it is, its name there, and it. */
export interface Field {
  /** A JSON Pointer to it from the document (`/data/items/0`), unique in the tree. */
  path: string;
  name: string;
  value: unknown;
}

/** A path's next step, escaped as JSON Pointer has it (`~` as `~0`, `/` as `~1`). */
const step = (path: string, name: string) => `${path}/${name.replaceAll("~", "~0").replaceAll("/", "~1")}`;

/** A document's top rows: its id, its type, and its data, whose fields open under it. */
export function docFields(doc: Doc): Field[] {
  return [
    { path: "/id", name: "id", value: doc.id },
    { path: "/type", name: "type", value: doc.type },
    { path: "/data", name: "data", value: doc.data },
  ];
}

/** Whether a field opens: an object or array with something in it. */
export function hasFields(f: Field): boolean {
  return typeof f.value === "object" && f.value !== null && Object.keys(f.value).length > 0;
}

/** An object's fields or an array's items, read only when its row is opened. */
export function fieldsOf(f: Field): Field[] {
  if (typeof f.value !== "object" || f.value === null) return [];
  return Object.entries(f.value).map(([name, value]) => ({ path: step(f.path, name), name, value }));
}

/** A value in its row: text's first line, a number or the like, or how much an object or array holds. */
export function valueText(v: unknown): string {
  if (Array.isArray(v)) return `[${countText(v.length, "item", "items")}]`;
  if (typeof v === "object" && v !== null) {
    const n = Object.keys(v).length;
    return `{${countText(n, "field", "fields")}}`;
  }
  const text = typeof v === "string" ? v : String(JSON.stringify(v));
  const line = text.split("\n", 1)[0]!;
  const more = line.length < text.length;
  return line.length > MAX_VALUE ? `${line.slice(0, MAX_VALUE)}…` : more ? `${line} …` : line;
}

/** What "Copy value" puts on the clipboard: text as it is, anything else as indented JSON. */
export function copyText(v: unknown): string {
  return typeof v === "string" ? v : String(JSON.stringify(v, null, 2));
}

/** A value's JSON type: string, number, boolean, null, object or array. */
export function typeName(v: unknown): string {
  return v === null ? "null" : Array.isArray(v) ? "array" : typeof v;
}

/** An app's grants in a line: capabilities, then types and what it may do with them. */
export function grantsLine(grants: Grant[]): string {
  if (grants.length === 0) return "No grants: it sees only what it created.";
  const parts = grants.map((g) => {
    if ("capability" in g) return g.capability;
    const filtered = g.filter && Object.keys(g.filter).length > 0 ? " (some)" : "";
    const type = g.type === "*" ? "every type" : g.type;
    return `${type}: ${g.access.join(", ")}${filtered}`;
  });
  return `Grants: ${parts.join(" · ")}`;
}

/** Types by name, with their counts. */
export function typeRows(types: Record<string, number>): { type: string; count: number }[] {
  return Object.entries(types)
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([type, count]) => ({ type, count }));
}
