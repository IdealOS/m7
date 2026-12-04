// What the Data tab shows, apart from drawing it: a document's line in the list,
// its JSON, and the inspected app's grants in a line.

import type { Doc, Grant } from "@idealos/sdk";

/** Most documents the list follows, newest change first. */
export const MAX_DOCS = 100;

/** Most characters of a document's JSON shown; past it, it's cut. */
export const MAX_JSON = 20_000;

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

/** A document as JSON, its data indented, cut at `MAX_JSON` characters. */
export function docJson(doc: Doc): string {
  const json = JSON.stringify({ id: doc.id, type: doc.type, data: doc.data }, null, 2);
  return json.length > MAX_JSON ? `${json.slice(0, MAX_JSON)}\n… (${json.length - MAX_JSON} more characters)` : json;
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
