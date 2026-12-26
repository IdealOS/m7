// What Music remembers between runs, as the values of Setting documents: the
// song tables' column widths, how each kind of table is sorted, where the
// bar with what's playing goes, and whether songs have the column browser. This
// is the checking and trimming of those values, apart from the database so it can
// be tested on its own; the SDK's `stored` reads and writes them.

import type { Sort } from "@idealos/sdk";

/** The Setting keys Music keeps (its manifest lets it write only these). */
export const COLUMNS_KEY = "music.columns";
export const SORTS_KEY = "music.sorts";
export const PLAYER_KEY = "music.player";
export const BROWSER_KEY = "music.browser";

/** The narrowest and widest a remembered column can be. */
const MIN_WIDTH = 24;
const MAX_WIDTH = 2000;
/** The most tables whose sorts are kept: playlists come and go, so the
 * longest unsorted are let go. */
export const MAX_SORTS = 200;

/** Column widths by key, from a stored value: only sensible widths of
 * reasonable keys, anything else left out. */
export function widthsFrom(v: unknown): Record<string, number> {
  if (typeof v !== "object" || v === null || Array.isArray(v)) return {};
  const out: Record<string, number> = {};
  for (const [k, w] of Object.entries(v)) {
    if (k.length <= 32 && typeof w === "number" && Number.isFinite(w)) out[k] = Math.round(Math.min(MAX_WIDTH, Math.max(MIN_WIDTH, w)));
  }
  return out;
}

/** Each table's sort by its view (`songs`, `album`, `playlist:ID`), from a
 * stored value, malformed ones left out. */
export function sortsFrom(v: unknown): Record<string, Sort> {
  if (typeof v !== "object" || v === null || Array.isArray(v)) return {};
  const out: Record<string, Sort> = {};
  for (const [view, s] of Object.entries(v).slice(-MAX_SORTS)) {
    const { key, dir } = (s ?? {}) as { key?: unknown; dir?: unknown };
    if (typeof key === "string" && key.length <= 32 && (dir === "asc" || dir === "desc")) out[view] = { key, dir };
  }
  return out;
}

/** Where the bar with what's playing goes. */
export type PlayerPlace = "top" | "bottom";

/** Where the bar goes, from a stored value: along the bottom unless it says the top. */
export const playerFrom = (v: unknown): PlayerPlace => (v === "top" ? "top" : "bottom");

/** Whether songs have the column browser over them, from a stored value: not unless it says so. */
export const browserFrom = (v: unknown): boolean => v === true;

/** `sorts` with `view` sorted by `sort` now: none, or the table's own order
 * (`order`, ascending), forgets it. The latest goes last, and only the
 * latest `MAX_SORTS` are kept. */
export function withSort(sorts: Record<string, Sort>, view: string, sort: Sort | undefined): Record<string, Sort> {
  const rest = Object.entries(sorts).filter(([v]) => v !== view);
  const own = sort === undefined || (sort.key === "order" && sort.dir === "asc");
  const all = own ? rest : [...rest, [view, sort] as const];
  return Object.fromEntries(all.slice(-MAX_SORTS));
}
