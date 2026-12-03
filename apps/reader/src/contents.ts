// A Document's table of contents, as the Reader lists it: read from the
// Document's `outline`, checked, and which entry a page is under. Apart from the
// UI so it can be tested on its own.

export interface Entry {
  title: string;
  /** From 1; missing when it goes nowhere in this file. */
  page?: number;
  depth: number;
}

/** The most entries kept: a long book's contents shouldn't fill memory. */
const MOST = 500;

/** The outline from a Document's `outline`, malformed entries left out. */
export function entriesFrom(v: unknown, pages: number): Entry[] {
  if (!Array.isArray(v)) return [];
  const out: Entry[] = [];
  for (const e of v.slice(0, MOST)) {
    const { title, page, depth } = (e ?? {}) as { title?: unknown; page?: unknown; depth?: unknown };
    if (typeof title !== "string" || !Number.isInteger(depth)) continue;
    const goes = Number.isInteger(page) && (page as number) >= 1 && (page as number) <= pages;
    out.push({ title: title.trim() || "Untitled", depth: Math.min(6, Math.max(0, depth as number)), ...(goes ? { page: page as number } : {}) });
  }
  return out;
}

/** The entry page `page` is under: the last that goes to it or before. */
export function entryAt(entries: readonly Entry[], page: number): number | undefined {
  let at: number | undefined;
  entries.forEach((e, i) => {
    if (e.page !== undefined && e.page <= page) at = i;
  });
  return at;
}

