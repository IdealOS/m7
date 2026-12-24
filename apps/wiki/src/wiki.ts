// The Wiki app's logic, apart from its window: where Back and Forward go,
// what a link does, and what the folder of archives is called.

import { byteText } from "../../../sdk/src/bytes.ts";
import { countText } from "../../../sdk/src/count.ts";

/** A page visited: the archive it's in and its path there (`null` for the
 * archive's main page until it's been shown). */
export interface Visit {
  readonly archive: string;
  readonly path: string | null;
}

/** The page a window was showing before a restart, from what it kept. */
export function visitKept(v: unknown): Visit | undefined {
  const { archive, path } = (v ?? {}) as { archive?: unknown; path?: unknown };
  if (typeof archive !== "string" || !(path === null || typeof path === "string")) return undefined;
  return { archive, path };
}

/** The pages visited, oldest first, and which is shown. */
export interface History {
  readonly visits: readonly Visit[];
  readonly at: number;
}

/** The most pages Back goes through. */
export const MAX_HISTORY = 200;

export const emptyHistory: History = { visits: [], at: -1 };

export type HistoryAction =
  | { kind: "visit"; visit: Visit }
  | { kind: "back" }
  | { kind: "forward" }
  /** The page shown turned out to be at `path` (the main page, a redirect). */
  | { kind: "arrived"; path: string };

/** `h` after `a`. Visiting drops whatever was ahead, as browsers do, and a
 * visit to the page already shown is no visit. */
export function history(h: History, a: HistoryAction): History {
  switch (a.kind) {
    case "visit": {
      const now = current(h);
      if (now && now.archive === a.visit.archive && now.path !== null && now.path === a.visit.path) return h;
      const visits = [...h.visits.slice(0, h.at + 1), a.visit].slice(-MAX_HISTORY);
      return { visits, at: visits.length - 1 };
    }
    case "back":
      return canGoBack(h) ? { ...h, at: h.at - 1 } : h;
    case "forward":
      return canGoForward(h) ? { ...h, at: h.at + 1 } : h;
    case "arrived": {
      const now = current(h);
      if (!now || now.path === a.path) return h;
      const visits = h.visits.map((v, i) => (i === h.at ? { ...v, path: a.path } : v));
      return { ...h, visits };
    }
  }
}

export function current(h: History): Visit | undefined {
  return h.visits[h.at];
}

export const canGoBack = (h: History): boolean => h.at > 0;
export const canGoForward = (h: History): boolean => h.at < h.visits.length - 1;

/** What following a link in an article does: open a web page in the Web app,
 * show another article (zimd resolves the link against the page it's on), or
 * nothing (mail, phone numbers, the archive's own files of other kinds). */
export type LinkTarget = { kind: "web"; url: string } | { kind: "article"; link: string } | { kind: "none" };

export function linkTarget(href: string): LinkTarget {
  const h = href.trim();
  const scheme = /^([a-z][a-z0-9+.-]*):/i.exec(h)?.[1]?.toLowerCase();
  if (scheme === "http" || scheme === "https") return { kind: "web", url: h };
  if (scheme !== undefined || h === "") return { kind: "none" };
  return { kind: "article", link: h };
}

/** A file's size in words, as the list of archives shows it. */
export function sizeText(bytes: number, locale?: string): string {
  return byteText(bytes, { locale });
}

/** How many articles, in words. */
export function articlesText(n: number, locale?: string): string {
  return countText(n, "article", "articles", locale);
}

/** The text sizes Zoom In and Zoom Out step through. */
export const TEXT_SCALES = [0.8, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2];

/** The next size up (`by` 1) or down (-1) from `now`. */
export function stepScale(now: number, by: 1 | -1): number {
  const i = TEXT_SCALES.findIndex((s) => s >= now - 1e-6);
  const at = i === -1 ? TEXT_SCALES.length - 1 : i;
  const next = TEXT_SCALES[Math.min(TEXT_SCALES.length - 1, Math.max(0, at + by))];
  return next ?? 1;
}
