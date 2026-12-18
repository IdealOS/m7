// History: a `PageVisit` document for each page opened, and the rules for
// keeping and listing them, apart from the database and the window so they can
// be tested on their own. main.ts records the visits; sidebar.ts lists them.
//
// A visit is written once and never changed (when is its `$created`), so a page
// opened again adds a document rather than rewriting one: no versions pile up,
// and two windows can't race on one document.

import type { Doc } from "@idealos/sdk";
import { comparable } from "./bookmarks.ts";

export const VISIT = "PageVisit";

/** How long visits are kept. */
export const KEEP_DAYS = 90;
export const DAY_MS = 24 * 60 * 60 * 1000;

/** How long a page settles before its visit is written: a redirect, or its title
 * arriving after its address, changes it meanwhile. */
export const SETTLE_MS = 1500;

/** The most visits the list reads. */
export const LIST_LIMIT = 1000;

export interface Visit {
  id: string;
  url: string;
  /** The page's title, or its address when it had none. */
  title: string;
  /** When it was opened (ms). */
  at: number;
}

/** A document as a visit, or undefined if it has no address. */
export function visitOf(doc: Doc): Visit | undefined {
  const { url, title } = doc.data;
  if (typeof url !== "string" || url.trim() === "") return undefined;
  return { id: doc.id, url, at: doc.created, title: typeof title === "string" && title.trim() !== "" ? title : url };
}

/** Whether a page at `url` goes in the history: web pages only, not blank ones. */
export function recordable(url: string): boolean {
  return /^https?:\/\/[^/?#]/i.test(url.trim());
}

/**
 * Decides when a visit is written. Each change of address or title is `seen`;
 * once the page has stayed put for {@link SETTLE_MS} the visit is `write`n, unless
 * it's the page last written (a reload, or a link to a fragment on it).
 */
export function recorder(
  write: (url: string, title: string | undefined) => void,
  timers: { set: typeof setTimeout; clear: typeof clearTimeout } = { set: setTimeout, clear: clearTimeout },
) {
  let last: string | undefined;
  let pending: ReturnType<typeof setTimeout> | undefined;
  return {
    seen(url: string, title: string | undefined) {
      if (pending !== undefined) timers.clear(pending);
      pending = undefined;
      if (!recordable(url) || comparable(url) === last) return;
      pending = timers.set(() => {
        pending = undefined;
        last = comparable(url);
        write(url, title?.trim() || undefined);
      }, SETTLE_MS);
    },
    stop() {
      if (pending !== undefined) timers.clear(pending);
      pending = undefined;
    },
  };
}

/** One line of the history list: a day's heading, or a page. */
export type HistoryRow = { kind: "day"; key: string; label: string } | { kind: "visit"; key: string; visit: Visit };

/**
 * The history list: newest first, under a heading for each day, each page once a
 * day (its latest visit), and only the visits whose title or address hold every
 * word of `query`.
 */
export function historyRows(visits: readonly Visit[], query: string, now: number): HistoryRow[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  const sorted = [...visits].sort((a, b) => b.at - a.at);
  const rows: HistoryRow[] = [];
  let day = "";
  let seen = new Set<string>();
  for (const v of sorted) {
    if (words.length > 0) {
      const hay = `${v.title} ${v.url}`.toLowerCase();
      if (!words.every((w) => hay.includes(w))) continue;
    }
    const label = dayLabel(v.at, now);
    if (label !== day) {
      day = label;
      seen = new Set();
      rows.push({ kind: "day", key: `day:${label}`, label });
    }
    const page = comparable(v.url);
    if (seen.has(page)) continue;
    seen.add(page);
    rows.push({ kind: "visit", key: v.id, visit: v });
  }
  return rows;
}

const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const WEEKDAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/** What day `at` was, said from `now`: Today, Yesterday, a weekday this past
 * week, or a date. In local time. */
export function dayLabel(at: number, now: number): string {
  const day = (t: number) => {
    const d = new Date(t);
    return new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  };
  const days = Math.round((day(now) - day(at)) / DAY_MS);
  if (days <= 0) return "Today";
  if (days === 1) return "Yesterday";
  const d = new Date(at);
  if (days < 7) return WEEKDAYS[d.getDay()];
  const date = `${MONTHS[d.getMonth()]} ${d.getDate()}`;
  return d.getFullYear() === new Date(now).getFullYear() ? date : `${date}, ${d.getFullYear()}`;
}
