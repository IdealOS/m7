// The PDFs in the library, as the Reader's table lists them when it's started
// with nothing to open, and how its columns sort them. Apart from the UI, so
// the tests can check it.

import type { Sort } from "../../../sdk/src/ui.ts";
import { tagsOf } from "./facts.ts";

/** The fields the table needs from each Document. */
export const SHELF_FIELDS = ["title", "pages", "source", "created", "tags"];

/** The table's columns, by key. */
export type ShelfKey = "name" | "title" | "created" | "pages" | "tags";

export interface ShelfEntry {
  id: string;
  /** The file's name with its extension, or "" when it isn't known. */
  name: string;
  title: string;
  /** When the PDF says it was made, in ms since the epoch, if it does. */
  created?: number;
  pages?: number;
  /** Its tags, separated by commas. */
  tags: string;
}

interface DocLike {
  id: string;
  data: Record<string, unknown>;
}

/** The furthest from the epoch a Date can be, in ms: past it, formatting one throws. */
const MAX_DATE_MS = 8.64e15;

/** The last part of a source's path, or "" without one. */
function fileName(source: unknown): string {
  if (typeof source !== "object" || source === null) return "";
  const path = (source as { path?: unknown }).path;
  return typeof path === "string" ? (path.split("/").pop() ?? "").trim() : "";
}

/** `docs` as the table shows them, in no particular order (see `sortShelf`). */
export function shelfFrom(docs: readonly DocLike[]): ShelfEntry[] {
  return docs.map(({ id, data }) => {
    const name = fileName(data.source);
    const own = typeof data.title === "string" ? data.title.trim() : "";
    const entry: ShelfEntry = {
      id,
      name,
      // A PDF without a title goes by its file's name, less the extension.
      title: own || name.replace(/\.pdf$/i, "") || "Untitled document",
      tags: tagsOf(data).join(", "),
    };
    const { created, pages } = data;
    if (typeof created === "number" && Math.abs(created) <= MAX_DATE_MS) entry.created = created;
    if (typeof pages === "number" && Number.isInteger(pages) && pages > 0) entry.pages = pages;
    return entry;
  });
}

/** Text in order, case and accents aside. */
const compareText = (a: string, b: string) => a.localeCompare(b, undefined, { sensitivity: "base" });

/** `entries` sorted by a column. Ones with nothing in it come last whichever way
 * it's sorted, and ones the same in it go by title, then id. */
export function sortShelf(entries: readonly ShelfEntry[], sort: Sort): ShelfEntry[] {
  const key = sort.key as ShelfKey;
  const way = sort.dir === "desc" ? -1 : 1;
  const blank = (e: ShelfEntry) => e[key] === undefined || e[key] === "";
  const compare = (a: ShelfEntry, b: ShelfEntry): number => {
    if (blank(a) || blank(b)) return Number(blank(a)) - Number(blank(b));
    const [x, y] = [a[key], b[key]];
    return way * (typeof x === "number" && typeof y === "number" ? x - y : compareText(String(x), String(y)));
  };
  return [...entries].sort((a, b) => compare(a, b) || compareText(a.title, b.title) || a.id.localeCompare(b.id));
}
