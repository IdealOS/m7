// What the assistant lists for what's typed: the apps that match, then what the
// window behind it can do (its app's actions, by label), then the documents db's `find` found, grouped by kind, each with a line of context and
// the app it opens in. Pure, so it's tested without a desktop.
//
// Results come from providers (apps, documents; later settings, math and
// commands), each answering a query on its own; `rows` merges their answers
// into the one list the window shows.

import type { Hit, WindowAction, WindowActionsResult } from "@idealos/sdk";
import type { Match } from "./match.ts";

/** The kinds of document searched, in the order their groups are listed,
 * with each group's heading. Types not here (settings, accounts, an app's own
 * bookkeeping) aren't searched. */
export const KINDS: readonly (readonly [type: string, heading: string])[] = [
  ["Contact", "Contacts"],
  ["Email", "Mail"],
  ["Event", "Events"],
  ["Todo", "To-dos"],
  ["Project", "Projects"],
  ["TextDocument", "Notes"],
  ["Document", "Documents"],
  ["Track", "Music"],
  ["Playlist", "Playlists"],
  ["Video", "Videos"],
  ["Image", "Photos"],
  ["FeedItem", "Feeds"],
  ["Bookmark", "Bookmarks"],
];

/** The document types `find` is asked for. */
export const TYPES = KINDS.map(([type]) => type);

/** Documents are searched once this many letters are typed (apps from the first). */
export const DOCS_FROM = 2;

/** How many documents `find` is asked for, and how many of a kind are shown. */
export const FIND_LIMIT = 24;
export const PER_KIND = 3;

/** How many apps are shown above the documents. */
export const APPS_SHOWN = 4;

/** A row of the list: a group's heading, an app, or a document. */
export type Row =
  | { kind: "heading"; key: string; text: string }
  | { kind: "app"; key: string; id: string; name: string }
  | { kind: "action"; key: string; id: string; title: string; keys?: string }
  | { kind: "doc"; key: string; id: string; type: string; title: string; context: string; app?: string };

/** Whether `typed` is long enough to search documents for. */
export function searchesDocs(typed: string): boolean {
  return typed.trim().replace(/\s+/g, "").length >= DOCS_FROM;
}

/** The list for `apps`, `doable` and `hits`: Apps first, then what the window
 * behind does (under its title), then each kind's documents in
 * `KINDS` order, at most `PER_KIND` of each. `openers` names the app that
 * opens each type (from the apps' manifests), for the rows that have one. */
export function rows(apps: readonly Match[], doable: { title: string; actions: readonly WindowAction[] }, hits: readonly Hit[], openers: ReadonlyMap<string, string>, now: number): Row[] {
  const out: Row[] = [];
  if (apps.length > 0) {
    out.push({ kind: "heading", key: "h:apps", text: "Apps" });
    for (const m of apps.slice(0, APPS_SHOWN)) out.push({ kind: "app", key: `a:${m.app.id}`, id: m.app.id, name: m.app.name });
  }
  if (doable.actions.length > 0) {
    out.push({ kind: "heading", key: "h:actions", text: doable.title });
    for (const a of doable.actions) {
      out.push({ kind: "action", key: `x:${a.action}`, id: a.action, title: a.label, ...(a.keys ? { keys: a.keys } : {}) });
    }
  }
  const byType = new Map<string, Hit[]>();
  for (const h of hits) {
    const list = byType.get(h.type) ?? [];
    if (list.length < PER_KIND) list.push(h);
    byType.set(h.type, list);
  }
  for (const [type, heading] of KINDS) {
    const list = byType.get(type);
    if (!list?.length) continue;
    out.push({ kind: "heading", key: `h:${type}`, text: heading });
    for (const h of list) {
      const app = openers.get(type);
      out.push({
        kind: "doc",
        key: `d:${h.id}`,
        id: h.id,
        type,
        title: h.title || "Untitled",
        context: context(h, now),
        ...(app === undefined ? {} : { app }),
      });
    }
  }
  return out;
}

/** The line under a document's title: where the words were found in it, or
 * else when it last changed. */
export function context(h: Hit, now: number): string {
  const snippet = h.snippet?.replace(/\s+/g, " ").trim();
  if (snippet) return shortened(snippet, CONTEXT_CHARS);
  return when(h.updated, now);
}

/** About what fits on the row beside a title. */
export const CONTEXT_CHARS = 44;

/** `text` cut to at most `max` characters at a word's end, with "…". */
export function shortened(text: string, max: number): string {
  const chars = Array.from(text);
  if (chars.length <= max) return text;
  const cut = chars.slice(0, max - 1).join("");
  const space = cut.lastIndexOf(" ");
  return `${(space > max / 2 ? cut.slice(0, space) : cut).replace(/[\s.,;:]+$/, "")}…`;
}

/** `ms` (since the epoch) as a short time: today's as "today", then
 * "yesterday", days ago within a week, else a date. */
export function when(ms: number, now: number): string {
  const day = (t: number) => Math.floor(t / 86_400_000);
  const days = day(now) - day(ms);
  if (days <= 0) return "today";
  if (days === 1) return "yesterday";
  if (days < 7) return `${days} days ago`;
  const d = new Date(ms);
  return `${d.getUTCFullYear()}-${String(d.getUTCMonth() + 1).padStart(2, "0")}-${String(d.getUTCDate()).padStart(2, "0")}`;
}

/** No window behind the assistant, or none that says what it does. */
export const NO_ACTIONS: WindowActionsResult = { title: "", actions: [] };

/** The rows Up, Down and Enter move through and open: all but headings. */
export function choosable(list: readonly Row[]): Exclude<Row, { kind: "heading" }>[] {
  return list.filter((r): r is Exclude<Row, { kind: "heading" }> => r.kind !== "heading");
}

/** Which app opens each type, by name, from App documents' `opens` and `name`. */
export function openersOf(docs: readonly { data: Record<string, unknown> }[]): Map<string, string> {
  const out = new Map<string, string>();
  // The first by app id wins, as session's `open` picks.
  const sorted = [...docs].sort((a, b) => String(a.data.id).localeCompare(String(b.data.id)));
  for (const d of sorted) {
    const { name, opens } = d.data;
    if (typeof name !== "string" || !Array.isArray(opens)) continue;
    for (const t of opens) if (typeof t === "string" && !out.has(t)) out.set(t, name);
  }
  return out;
}

/**
 * Answers that come back in a different order than asked: `ask()` numbers a
 * question, and `fresh(n)` says whether question `n`'s answer is still the
 * latest asked, so a slow answer to an old query never replaces a newer one.
 */
export class Latest {
  private asked = 0;
  ask(): number {
    return ++this.asked;
  }
  fresh(n: number): boolean {
    return n === this.asked;
  }
}

/**
 * Runs one question at a time: asked while one is running, only the newest
 * waits, and it runs when that one ends. Typing fast then costs at most two
 * searches, not one queued in db per keystroke.
 */
export class OneAtATime<Q> {
  private running = false;
  private waiting: { q: Q } | undefined;
  private readonly run: (q: Q) => Promise<void>;
  constructor(run: (q: Q) => Promise<void>) {
    this.run = run;
  }
  ask(q: Q): void {
    if (this.running) {
      this.waiting = { q };
      return;
    }
    this.running = true;
    this.run(q)
      .catch(() => {})
      .finally(() => {
        this.running = false;
        const next = this.waiting;
        this.waiting = undefined;
        if (next) this.ask(next.q);
      });
  }
}
