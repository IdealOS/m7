// What {{NAME}} does with its documents, apart from the database and the
// window, so it can be tested with node --test (see test/items.test.ts).

import type { Doc } from "@idealos/sdk";

/** The document type {{NAME}} keeps its items in. Types are shared by every
 * app on the device, so it's named after the app. */
export const TYPE = "{{TYPE}}";

export type Sort = "newest" | "title";
export const SORTS: Sort[] = ["newest", "title"];

/** A stored sort, checked: anything else is the default. */
export function sortFrom(value: unknown): Sort {
  return value === "title" ? "title" : "newest";
}

/** An item's title, or a stand-in for an empty one. */
export function titleOf(doc: Doc): string {
  const t = doc.data.title;
  return typeof t === "string" && t.trim() !== "" ? t : "(untitled)";
}

/** The items in the order chosen. */
export function sorted(docs: readonly Doc[], sort: Sort): Doc[] {
  const out = [...docs];
  if (sort === "title") out.sort((a, b) => titleOf(a).localeCompare(titleOf(b)));
  else out.sort((a, b) => b.created - a.created);
  return out;
}
