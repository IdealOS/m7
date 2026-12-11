import { countText } from "../../../sdk/src/count.ts";
// The PDFs in the library, as the Reader lists them when it's started with
// nothing to open: each Document's title and page count, by title. Apart from
// the UI, so the tests can check it.

/** The fields the list needs from each Document. */
export const SHELF_FIELDS = ["title", "pages", "source"];

export interface ShelfEntry {
  id: string;
  title: string;
  /** "3 pages", or "" when the count isn't known. */
  detail: string;
}

interface DocLike {
  id: string;
  data: Record<string, unknown>;
}

/** The file name without its folders or extension: a title for a PDF without one. */
function nameOf(source: unknown): string | undefined {
  if (typeof source !== "object" || source === null) return undefined;
  const path = (source as { path?: unknown }).path;
  if (typeof path !== "string" || !path.trim()) return undefined;
  const name = path.split("/").pop() ?? path;
  return name.replace(/\.pdf$/i, "") || undefined;
}

/** `docs` as the list shows them, sorted by title (case and accents aside). */
export function shelfFrom(docs: readonly DocLike[]): ShelfEntry[] {
  return docs
    .map((d) => {
      const own = typeof d.data.title === "string" ? d.data.title.trim() : "";
      const title = own || nameOf(d.data.source) || "Untitled document";
      const pages = d.data.pages;
      const n = typeof pages === "number" && Number.isInteger(pages) && pages > 0 ? pages : undefined;
      return { id: d.id, title, detail: n === undefined ? "" : countText(n, "page", "pages") };
    })
    .sort((a, b) => a.title.localeCompare(b.title, undefined, { sensitivity: "base" }) || a.id.localeCompare(b.id));
}
