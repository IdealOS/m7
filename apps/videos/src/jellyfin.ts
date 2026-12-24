// What the Videos app knows about a Jellyfin library, without any UI. jellyfind
// keeps the library as documents (a `JellyfinServer` and `JellyfinItem`s, see
// crates/protocol/src/jellyfin.rs): this reads them, orders them, and says
// them in words. Kept apart so it can be tested on its own.

import type { Doc } from "@idealos/sdk";
import { clock } from "./videos.ts";
import { agoText } from "../../../sdk/src/date.ts";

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
  /** Its place in Next up, from 0, if the server says to watch it next. */
  nextUp?: number;
  /** A cached blob's hash. */
  poster?: string;
}

/** The `JellyfinServer`, as the app reads it. */
export interface Server {
  address: string;
  name: string;
  user: string;
  syncing: boolean;
  /** How far a sync has got, in libraries: from jellyfind's `watch`, not the document. */
  progress?: { done: number; total?: number | null };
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
  for (const k of ["index", "parentIndex", "year", "runtime", "added", "position", "nextUp"] as const) {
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

/** How the libraries are shown: their order, and whether watched things are left out. */
export interface Arrangement {
  sort: "name" | "added";
  unwatched: boolean;
}

/** The Setting keeping the arrangement (the manifest lets the app write only this one). */
export const ARRANGEMENT_KEY = "org.idealos.videos.library";

/** The orders, in words. */
export const SORTS: readonly { sort: Arrangement["sort"]; label: string }[] = [
  { sort: "name", label: "By name" },
  { sort: "added", label: "Newest first" },
];

/** An arrangement from a stored value; by name, showing everything, where it says nothing sensible. */
export function arrangementFrom(v: unknown): Arrangement {
  const { sort, unwatched } = (typeof v === "object" && v !== null ? v : {}) as Record<string, unknown>;
  return { sort: sort === "added" ? "added" : "name", unwatched: unwatched === true };
}

const byAdded = (a: Item, b: Item) => (b.added ?? 0) - (a.added ?? 0) || byName(a, b);

/** What a library shows: its films, series and videos, as `how` says. A series
 * counts as watched when the server says so: every episode is. */
export function shelf(items: readonly Item[], library: string, how: Arrangement = arrangementFrom(null)): Item[] {
  return items
    .filter((i) => i.library === library && (i.kind === "movie" || i.kind === "series" || i.kind === "video") && !(how.unwatched && i.played))
    .sort(how.sort === "added" ? byAdded : byName);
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

/** The episodes to watch next, in the server's order. One already started is
 * under Continue watching instead. */
export function nextUp(items: readonly Item[]): Item[] {
  return items
    .filter((i) => i.nextUp !== undefined && !i.played && !((i.position ?? 0) > 0))
    .sort((a, b) => a.nextUp! - b.nextUp! || byIndex(a, b));
}

/** An item where shows are mixed (Next up, Continue watching): an episode goes
 * by its show's name, with its own under it. */
export function mixedTitle(i: Item): { name: string; under: string } {
  if (i.kind !== "episode" || !i.seriesName) return { name: i.name, under: subtitle(i) };
  const place = i.parentIndex !== undefined && i.index !== undefined ? `S${i.parentIndex} E${i.index} · ` : "";
  return { name: i.seriesName, under: `${place}${i.name}` };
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

/** A time ago in words: "now", "5 minutes ago", "3 hours ago", "yesterday", "2 days ago". */
export function ago(then: number, now: number, locale?: string): string {
  return agoText(then, now, locale);
}

/** How syncing goes, in a line for the toolbar. */
export function syncText(s: Server, now: number): string {
  if (s.syncing) {
    const p = s.progress;
    return p && p.total ? `Syncing… ${p.done} of ${p.total} libraries` : "Syncing…";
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
  | { kind: "next" }
  | { kind: "library"; jid: string };

export type Row = { heading: string } | { place: Place; text: string; icon: string };

/** The key a place is known by. */
export function placeKey(p: Place): string {
  return p.kind === "library" ? `library:${p.jid}` : p.kind;
}

/** The sidebar's rows. */
export function sidebarRows(server: Server | null, libraries: readonly Item[], continuing: number, next: number): Row[] {
  const rows: Row[] = [{ heading: "This device" }, { place: { kind: "device" }, text: "Videos", icon: "hard-drive" }];
  rows.push({ heading: server ? server.name : "Jellyfin" });
  if (!server) {
    rows.push({ place: { kind: "signin" }, text: "Sign in…", icon: "log-in" });
    return rows;
  }
  if (continuing > 0) rows.push({ place: { kind: "continue" }, text: "Continue watching", icon: "circle-play" });
  if (next > 0) rows.push({ place: { kind: "next" }, text: "Next up", icon: "skip-forward" });
  for (const l of libraries) {
    const i = l.collection === "movies" ? "film" : l.collection === "tvshows" ? "tv" : "clapperboard";
    rows.push({ place: { kind: "library", jid: l.jid }, text: l.name, icon: i });
  }
  return rows;
}

/** A sound or subtitle track, as the jellyfin service lists them. */
export interface Track {
  /** The server's number for it. */
  index: number;
  label: string;
}

/** The tracks an item has, and the ones it's playing with. */
export interface Tracks {
  audio: Track[];
  subtitles: Track[];
  /** `Track.index`es; null is none. */
  playing: { audio: number | null; subtitle: number | null };
}

/** The choice of no subtitles. */
export const NO_SUBTITLES = "No subtitles";

/** The tracks' labels to choose from, each told from the others: a picker
 * knows a choice only by its label, and files do name two tracks the same. */
export function trackLabels(tracks: Track[]): string[] {
  const seen = new Map<string, number>();
  return tracks.map(({ label }) => {
    const n = (seen.get(label) ?? 0) + 1;
    seen.set(label, n);
    return n === 1 ? label : `${label} (${n})`;
  });
}

/** The label of track `index`, or `none` if it's not one of them. */
export function labelOf(tracks: Track[], index: number | null, none = ""): string {
  return trackLabels(tracks)[tracks.findIndex((t) => t.index === index)] ?? none;
}

/** The index of the track labelled `label`, or null. */
export function trackOf(tracks: Track[], label: string): number | null {
  return tracks[trackLabels(tracks).indexOf(label)]?.index ?? null;
}
