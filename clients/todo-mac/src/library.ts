// The library's documents as the window shows them: what each kind is called, its
// file and thumbnail, and the words that go with it. And the list of them, a page at
// a time, kept up to date with the database.

import { tagsOf } from "../../../apps/editor/src/tags.ts";
import type { Backend } from "./backend.ts";
import { errorText } from "./hooks.ts";
import type { Doc } from "./sdk-types.ts";

/** What the library lists together (`Kind` in src-tauri/src/library.rs). */
export type Kind = "everything" | "photos" | "documents" | "music" | "videos" | "albums" | "playlists";

/** The library's places in the sidebar. */
export type Section = "everything" | "photos" | "documents" | "music" | "videos" | "query";

export const SECTIONS: { section: Section; name: string }[] = [
  { section: "everything", name: "Everything" },
  { section: "photos", name: "Photos" },
  { section: "documents", name: "Documents" },
  { section: "music", name: "Music" },
  { section: "videos", name: "Videos" },
  { section: "query", name: "Query" },
];

export const LIBRARY_TYPES = ["Document", "Image", "Album", "Video", "Sound", "Track", "Playlist"];

/** What a document is, in a word. */
const NAMES: Record<string, string> = {
  Document: "PDF",
  Image: "Photo",
  Album: "Album",
  Video: "Video",
  Sound: "Sound",
  Track: "Song",
  Playlist: "Playlist",
};

export const kindName = (d: Doc): string => NAMES[d.type] ?? d.type;

const text = (d: Doc, field: string): string => {
  const v = d.data[field];
  return typeof v === "string" ? v.trim() : "";
};
const num = (d: Doc, field: string): number | undefined => {
  const v = d.data[field];
  return typeof v === "number" ? v : undefined;
};
const blob = (d: Doc, field: string): string | undefined => {
  const v = d.data[field];
  return typeof v === "object" && v !== null && "$blob" in v && typeof v.$blob === "string" ? v.$blob : undefined;
};
const count = (d: Doc, field: string): number => {
  const v = d.data[field];
  return Array.isArray(v) ? v.length : 0;
};
const many = (n: number, one: string, more: string) => `${n.toLocaleString()} ${n === 1 ? one : more}`;

export const day = (ms: number): string =>
  new Date(ms).toLocaleDateString(undefined, { year: "numeric", month: "short", day: "numeric" });

/** "3:05", or "1:02:09" from an hour. */
export function length(seconds: number | undefined): string {
  if (seconds === undefined) return "";
  const s = Math.round(seconds);
  const two = (n: number) => String(n).padStart(2, "0");
  const [h, m] = [Math.floor(s / 3600), Math.floor(s / 60) % 60];
  return h > 0 ? `${h}:${two(m)}:${two(s % 60)}` : `${m}:${two(s % 60)}`;
}

export const libraryTitle = (d: Doc): string => {
  const title = text(d, "title") || text(d, "name") || text(d, "caption");
  if (title) return title;
  const taken = num(d, "taken");
  return d.type === "Image" && taken !== undefined ? `Photo, ${day(taken)}` : `Untitled ${kindName(d).toLowerCase()}`;
};

const size = (d: Doc): string => {
  const [w, h] = [num(d, "width"), num(d, "height")];
  return w && h ? `${w} × ${h}` : "";
};

/** A detail with its name, for a list's column or the panel. */
export interface Detail {
  name: string;
  value: string;
}

/** What there is to say of a document besides its title. */
export function details(d: Doc): Detail[] {
  const pages = num(d, "pages");
  const taken = num(d, "taken");
  const made = num(d, "created");
  const all: Record<string, [string, string][]> = {
    Image: [
      ["Taken", taken === undefined ? "" : day(taken)],
      ["Size", size(d)],
      ["Camera", text(d, "camera")],
    ],
    Document: [
      ["Author", text(d, "author")],
      ["Pages", pages === undefined ? "" : String(pages)],
      ["Date", made === undefined ? "" : day(made)],
      ["Subject", text(d, "subject")],
      ["Summary", text(d, "summary")],
      ["Password", d.data.locked === true ? "Needed to read it" : ""],
    ],
    Track: [
      ["Artist", text(d, "artist") || text(d, "albumArtist")],
      ["Album", text(d, "album")],
      ["Track", String(num(d, "trackNumber") ?? "")],
      ["Year", String(num(d, "year") ?? "")],
      ["Genre", text(d, "genre")],
      ["Length", length(num(d, "duration"))],
    ],
    Video: [
      ["Length", length(num(d, "duration"))],
      ["Size", size(d)],
    ],
    Album: [["Photos", String(count(d, "photos"))]],
    Playlist: [["Songs", d.data.smart ? "Found by a rule, in the device's Music app" : String(count(d, "tracks"))]],
    Sound: [["Made by", d.data.melody ? "A melody" : "Synth Lab"]],
  };
  const tagged: [string, string] = ["Tags", tagsOf(d).join(", ")];
  return [...(all[d.type] ?? []), tagged, ["Added", day(d.created)] as const]
    .filter(([, value]) => value !== "")
    .map(([name, value]) => ({ name, value }));
}

export const detail = (d: Doc, name: string): string => details(d).find((x) => x.name === name)?.value ?? "";

/** The most telling details, on one line. */
export function about(d: Doc): string {
  if (d.type === "Album") return many(count(d, "photos"), "photo", "photos");
  if (d.type === "Playlist") return d.data.smart ? "Smart playlist" : many(count(d, "tracks"), "song", "songs");
  if (d.type === "Document") {
    const pages = num(d, "pages");
    return [text(d, "author"), pages === undefined ? "" : many(pages, "page", "pages")].filter(Boolean).join(" · ");
  }
  const said: Record<string, string[]> = {
    Track: ["Artist", "Album", "Length"],
    Image: ["Taken", "Camera"],
    Video: ["Length", "Size"],
  };
  return (said[d.type] ?? [])
    .map((n) => detail(d, n))
    .filter(Boolean)
    .join(" · ");
}

/** The blob to show small for a document, if it has a picture. */
export const thumbnail = (d: Doc): string | undefined =>
  blob(d, "thumb") ?? blob(d, "thumbnail") ?? blob(d, "poster") ?? blob(d, "artwork") ?? blob(d, "display");

/** The blob to show large for a photo. */
export const picture = (d: Doc): string | undefined => blob(d, "display") ?? blob(d, "blob");

/** Degrees to turn a photo by, as set in Photos. The picture itself says how it was held. */
export const turned = (d: Doc): number => (d.type === "Image" ? ((num(d, "turn") ?? 0) % 4) * 90 : 0);

/** Whether a document has a file to open. */
export const hasFile = (d: Doc): boolean =>
  (blob(d, "blob") ?? blob(d, "audio") ?? (d.type === "Video" ? blob(d, "video") : undefined)) !== undefined;

/** A list's column after the title. */
export interface Column {
  name: string;
  of(d: Doc): string;
  /** What to sort by, where the words don't sort as what they say does. */
  by?(d: Doc): number | undefined;
}

const words = (name: string): Column => ({ name, of: (d) => detail(d, name) });
const ADDED: Column = { name: "Added", of: (d) => day(d.created), by: (d) => d.created };
const LENGTH: Column = { ...words("Length"), by: (d) => num(d, "duration") };

export const COLUMNS: Record<Exclude<Section, "query">, Column[]> = {
  photos: [],
  everything: [{ name: "Kind", of: kindName }, { name: "About", of: about }, ADDED],
  documents: [
    words("Author"),
    { ...words("Pages"), by: (d) => num(d, "pages") },
    { ...words("Date"), by: (d) => num(d, "created") },
  ],
  music: [words("Artist"), words("Album"), LENGTH],
  videos: [
    LENGTH,
    { ...words("Size"), by: (d) => (num(d, "width") ?? 0) * (num(d, "height") ?? 0) || undefined },
    ADDED,
  ],
};

/** The column of titles, which every list has first. */
export const NAME: Column = { name: "Name", of: libraryTitle };

/** An order the user chose, by a column. */
export interface Sort {
  column: Column;
  descending: boolean;
}

// As the Finder does: "Track 2" before "Track 10", whatever the case.
const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });

/** `docs` in the order of `sort`. Those with nothing in the column come last either way, and
 * those with the same stay in the order they were in. */
export function sorted(docs: readonly Doc[], { column, descending }: Sort): Doc[] {
  const way = descending ? -1 : 1;
  return docs
    .map((doc) => ({ doc, key: column.by ? column.by(doc) : column.of(doc) || undefined }))
    .sort(({ key: a }, { key: b }) => {
      if (a === undefined || b === undefined) return Number(a === undefined) - Number(b === undefined);
      return way * (typeof a === "number" && typeof b === "number" ? a - b : collator.compare(String(a), String(b)));
    })
    .map(({ doc }) => doc);
}

/** How far a list has been read, to ask for the page after. */
export type Next = Record<string, number>;

export interface Page {
  docs: Doc[];
  next?: Next;
}

export interface What {
  kind: Kind;
  /** An album or playlist, for only what's in it. */
  within?: string;
  /** Words to search for. */
  text: string;
  /** Another order than the list's own. */
  sort?: Sort;
}

export interface ListState {
  loaded: boolean;
  docs: readonly Doc[];
  /** Whether there's more to load. */
  more: boolean;
  error: string | null;
}

export interface LibraryList {
  state(): ListState;
  subscribe(f: () => void): () => void;
  /** Load the list, and again when sync brings changes in, until the function it returns is called. */
  start(): () => void;
  /** List something else. */
  show(what: What): void;
  /** Load the next page. */
  more(): void;
}

/** Documents of a sorted list shown at a time. */
const SHOWN = 120;

/**
 * The list of `what`. With `whole`, every page of it at once.
 *
 * The database gives a page at a time in the list's own order. Another order is by what the
 * window says of a document, which the database doesn't know, so all of it is loaded and
 * sorted here, and only as much shown as has been scrolled to.
 */
export function libraryList(backend: Backend, what: What, whole = false): LibraryList {
  let state: ListState = { loaded: false, docs: [], more: false, error: null };
  const watchers = new Set<() => void>();
  const set = (patch: Partial<ListState>) => {
    state = { ...state, ...patch };
    for (const f of watchers) f();
  };
  /** What has been loaded, in the list's own order. */
  let held: Doc[] = [];
  let next: Next | undefined;
  // Counts the loads, so an answer to an earlier one is dropped.
  let latest = 0;
  let adding = false;

  /** Show the first `n` of what's loaded, in the order wanted. */
  const arrange = (n: number) => {
    const all = what.sort ? sorted(held, what.sort) : held;
    set({ loaded: true, docs: all.slice(0, n), more: all.length > n || next !== undefined, error: null });
  };
  /** Read the list from the start, and show at least `n` documents of it. */
  const load = async (n: number) => {
    const mine = ++latest;
    const { kind, within, text, sort } = what;
    const enough = sort ? Infinity : n;
    try {
      let docs: Doc[] = [];
      let page: Page | undefined;
      if (text.trim()) docs = await backend.searchLibrary(kind, text);
      else {
        do {
          page = await backend.library(kind, within, page?.next);
          docs = [...docs, ...page.docs];
        } while (page.next && docs.length < enough && mine === latest);
      }
      if (mine !== latest) return;
      held = docs;
      next = page?.next;
      arrange(sort ? Math.max(n, SHOWN) : docs.length);
    } catch (e) {
      if (mine === latest) set({ loaded: true, error: errorText(e) });
    }
  };
  const add = async () => {
    if (state.docs.length < held.length) return arrange(state.docs.length + SHOWN);
    if (!next || adding) return;
    adding = true;
    const mine = latest;
    try {
      const page = await backend.library(what.kind, what.within, next);
      if (mine !== latest) return;
      const have = new Set(held.map((d) => d.id));
      held = [...held, ...page.docs.filter((d) => !have.has(d.id))];
      next = page.next;
      arrange(held.length);
    } catch (e) {
      if (mine === latest) set({ error: errorText(e) });
    } finally {
      adding = false;
    }
  };

  return {
    state: () => state,
    subscribe: (f) => {
      watchers.add(f);
      return () => void watchers.delete(f);
    },
    start: () => {
      void load(whole ? Infinity : 1);
      // As much of it as was there, so it stays where it was scrolled to.
      const stop = backend.onDocsChanged(() => void load(whole ? Infinity : state.docs.length));
      return () => {
        latest++;
        stop();
      };
    },
    show: (w) => {
      what = w;
      void load(1);
    },
    more: () => void add(),
  };
}
