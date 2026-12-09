// What the Videos app knows about a Jellyfin library, without any UI. jellyfind
// keeps the library as documents (a `JellyfinServer` and `JellyfinItem`s, see
// crates/protocol/src/jellyfin.rs): this reads them, orders them, and says
// them in words. Kept apart so it can be tested on its own.

import type { Doc } from "@idealos/sdk";
import { clock } from "./videos.ts";

export const SERVER = "JellyfinServer";
export const ITEM = "JellyfinItem";
export const SERVICE = "jellyfin";

export type Kind = "library" | "movie" | "series" | "season" | "episode" | "video";

/** One `JellyfinItem`, as the app reads it. */
export interface Item {
  /** The document's id. */
  id: string;
  /** The server's id. */
  jid: string;
  kind: Kind;
  name: string;
  sortName: string;
  library?: string;
  collection?: string;
  series?: string;
  seriesName?: string;
  season?: string;
  index?: number;
  parentIndex?: number;
  year?: number;
  overview?: string;
  /** Seconds. */
  runtime?: number;
  added?: number;
  played: boolean;
  /** Where the user stopped, in seconds. */
  position?: number;
  /** A cached blob's hash. */
  poster?: string;
}

/** The `JellyfinServer`, as the app reads it. */
export interface Server {
  address: string;
  name: string;
  user: string;
  syncing: boolean;
  progress?: { done: number; total: number };
  lastSync?: number;
  error?: string;
}

const KINDS: readonly string[] = ["library", "movie", "series", "season", "episode", "video"];
const isNum = (v: unknown): v is number => typeof v === "number" && Number.isFinite(v);
const str = (v: unknown): string | undefined => (typeof v === "string" && v !== "" ? v : undefined);

/** A document as an item, or null if it isn't one. */
export function itemOf(d: Doc): Item | null {
  const data = d.data as Record<string, unknown>;
  const jid = str(data.jid);
  const kind = str(data.kind);
  if (!jid || !kind || !KINDS.includes(kind)) return null;
  const name = str(data.name) ?? "Untitled";
  const it: Item = { id: d.id, jid, kind: kind as Kind, name, sortName: (str(data.sortName) ?? name).toLowerCase(), played: data.played === true };
  for (const k of ["library", "collection", "series", "seriesName", "season", "overview"] as const) {
    const v = str(data[k]);
    if (v) it[k] = v;
  }
  for (const k of ["index", "parentIndex", "year", "runtime", "added", "position"] as const) {
    const v = data[k];
    if (isNum(v) && v >= 0) it[k] = v;
  }
  const poster = str(data.poster);
  if (poster && poster.length === 64) it.poster = poster;
  return it;
}

/** The server document as a server, or null. */
export function serverOf(d: Doc | undefined): Server | null {
  if (!d) return null;
  const data = d.data as Record<string, unknown>;
  const address = str(data.address);
  if (!address) return null;
  const s: Server = { address, name: str(data.serverName) ?? address, user: str(data.user) ?? "", syncing: data.syncing === true };
  const p = data.progress as { done?: unknown; total?: unknown } | null | undefined;
  if (p && isNum(p.done) && isNum(p.total)) s.progress = { done: p.done, total: p.total };
  if (isNum(data.lastSync)) s.lastSync = data.lastSync;
  const e = str(data.error);
  if (e) s.error = e;
  return s;
}

const byName = (a: Item, b: Item) => a.sortName.localeCompare(b.sortName) || a.jid.localeCompare(b.jid);
const byIndex = (a: Item, b: Item) =>
  (a.parentIndex ?? 0) - (b.parentIndex ?? 0) || (a.index ?? 1e9) - (b.index ?? 1e9) || byName(a, b);

/** The libraries, by name. */
export function libraries(items: readonly Item[]): Item[] {
  return items.filter((i) => i.kind === "library").sort(byName);
}

/** What a library shows: its films, series and videos, by name. */
export function shelf(items: readonly Item[], library: string): Item[] {
  return items.filter((i) => i.library === library && (i.kind === "movie" || i.kind === "series" || i.kind === "video")).sort(byName);
}

/** A series' seasons, in order, each with its episodes in order. Episodes with
 * no season (specials the server didn't place) come last, under "Other". */
export function seasons(items: readonly Item[], series: string): { season: Item | null; episodes: Item[] }[] {
  const mine = items.filter((i) => i.series === series);
  const list = mine.filter((i) => i.kind === "season").sort(byIndex);
  const episodes = mine.filter((i) => i.kind === "episode").sort(byIndex);
  const out: { season: Item | null; episodes: Item[] }[] = list.map((season) => ({
    season,
    episodes: episodes.filter((e) => e.season === season.jid),
  }));
  const placed = new Set(list.map((s) => s.jid));
  const other = episodes.filter((e) => !e.season || !placed.has(e.season));
  if (other.length > 0) out.push({ season: null, episodes: other });
  return out.filter((s) => s.episodes.length > 0 || s.season !== null);
}

/** Films, episodes and videos started and not finished, by name. */
export function continuing(items: readonly Item[]): Item[] {
  return items.filter((i) => i.position !== undefined && i.position > 0 && !i.played && i.kind !== "series").sort(byName);
}

/** An item's line under its name: "2019 · 1:52:00", "S1 · E2 · 42:00". */
export function subtitle(i: Item): string {
  const parts: string[] = [];
  if (i.kind === "episode") {
    if (i.parentIndex !== undefined) parts.push(`S${i.parentIndex}`);
    if (i.index !== undefined) parts.push(`E${i.index}`);
  } else if (i.year !== undefined) {
    parts.push(String(i.year));
  }
  if (i.runtime !== undefined) parts.push(clock(i.runtime));
  return parts.join(" · ");
}

/** An episode's title in a list: "2. Fog Horn". */
export function episodeTitle(e: Item): string {
  return e.index !== undefined ? `${e.index}. ${e.name}` : e.name;
}

/** How far through it the user is, 0 to 1, or null if not started. */
export function progressOf(i: Item): number | null {
  if (i.position === undefined || i.runtime === undefined || i.runtime <= 0 || i.played) return null;
  return Math.min(1, Math.max(0, i.position / i.runtime));
}

/** A time ago in words: "just now", "5 minutes ago", "3 hours ago", "2 days ago". */
export function ago(then: number, now: number): string {
  const mins = Math.floor(Math.max(0, now - then) / 60_000);
  if (mins < 1) return "just now";
  if (mins < 60) return mins === 1 ? "a minute ago" : `${mins} minutes ago`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return hours === 1 ? "an hour ago" : `${hours} hours ago`;
  const days = Math.floor(hours / 24);
  return days === 1 ? "yesterday" : `${days} days ago`;
}

/** How syncing goes, in a line for the toolbar. */
export function syncText(s: Server, now: number): string {
  if (s.syncing) {
    const p = s.progress;
    return p && p.total > 0 ? `Syncing… ${p.done} of ${p.total} libraries` : "Syncing…";
  }
  if (s.error) return s.error;
  return s.lastSync !== undefined ? `Synced ${ago(s.lastSync, now)}` : "Not synced yet";
}

/** How many columns of `tile` wide tiles, `gap` apart, fit in `width`, with `padding` each side. */
export function columnsFor(width: number, tile: number, gap: number, padding: number): number {
  return Math.max(1, Math.floor((width - 2 * padding + gap) / (tile + gap)));
}

/** Words for why signing in failed, from the error jellyfind gave. */
export function loginProblem(e: unknown): string {
  const code = (e as { code?: unknown } | null)?.code;
  const message = e instanceof Error ? e.message : String((e as { message?: unknown } | null)?.message ?? e);
  switch (code) {
    case "denied":
      return "The server turned down that user name and password.";
    case "unreachable":
      return `Couldn't reach the server: ${message}`;
    default:
      return message || "Couldn't sign in.";
  }
}

/** Where the window is. */
export type Place =
  | { kind: "device" }
  | { kind: "signin" }
  | { kind: "continue" }
  | { kind: "library"; jid: string };

export type Row = { heading: string } | { place: Place; text: string; icon: string };

/** The key a place is known by. */
export function placeKey(p: Place): string {
  return p.kind === "library" ? `library:${p.jid}` : p.kind;
}

/** The sidebar's rows. */
export function sidebarRows(server: Server | null, libraries: readonly Item[], continuing: number): Row[] {
  const rows: Row[] = [{ heading: "This device" }, { place: { kind: "device" }, text: "Videos", icon: "hard-drive" }];
  rows.push({ heading: server ? server.name : "Jellyfin" });
  if (!server) {
    rows.push({ place: { kind: "signin" }, text: "Sign in…", icon: "log-in" });
    return rows;
  }
  if (continuing > 0) rows.push({ place: { kind: "continue" }, text: "Continue watching", icon: "circle-play" });
  for (const l of libraries) {
    const i = l.collection === "movies" ? "film" : l.collection === "tvshows" ? "tv" : "clapperboard";
    rows.push({ place: { kind: "library", jid: l.jid }, text: l.name, icon: i });
  }
  return rows;
}
