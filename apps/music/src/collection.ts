// What the listener keeps in the database besides the music: playlists, and
// each track's rating. Follows the Playlist documents with a live query and
// changes them through db, so other windows (and other devices, later) see the
// same thing. Made inside a window's build, so it stops when the window closes.

import { db, eraseChoice, onCleanup, signal, syncs, type Erasing } from "moxonkit";
import { move, PLAYLIST, playlistData, playlistsOf, removeAt, linksTo, type Playlist, type Rule } from "./playlists.ts";

/** Every rule, cleared: the base of a patch that replaces a smart playlist's rule. */
const CLEARED: Record<keyof Required<Rule>, null> = {
  minRating: null,
  addedWithinDays: null,
  played: null,
  artist: null,
  genre: null,
  order: null,
  limit: null,
};

export interface Collection {
  /** The listener's playlists (not the built-in ones), by name. */
  playlists(): Playlist[];
  /** Whether the playlists have arrived. */
  ready(): boolean;
  /** What last went wrong saving, if anything. */
  problem(): string;
  /** What was just deleted (a playlist, songs), which `restore` brings back. */
  deleted(): { name: string; changeSets: number[] } | null;
  rate(trackId: string, rating: number | null): void;
  /** Give these tracks (an album's) the cover whose blob this is. */
  setCover(trackIds: readonly string[], blob: string): void;
  /** Make a playlist; resolves to its id, or null if it failed. */
  create(name: string, content: { tracks: string[] } | { smart: Rule }): Promise<string | null>;
  rename(p: Playlist, name: string): void;
  setRule(p: Playlist, rule: Rule): void;
  add(p: Playlist, trackIds: string[]): void;
  /** Take out the tracks at these places, all in one change. */
  removeAt(p: Playlist, at: readonly number[]): void;
  move(p: Playlist, from: number, to: number): void;
  remove(p: Playlist): void;
  /** Delete songs from the library; `name` is what the notice calls them. */
  deleteTracks(name: string, trackIds: readonly string[]): void;
  restore(): void;
  /** Ask whether to delete songs for good, which the SDK's `eraseDialog` does; `name` is
   * what it calls them. */
  askErase(name: string, trackIds: readonly string[]): void;
  /** What the menus call that. */
  eraseChoice: () => string;
  /** What's being asked about, or null. */
  erasing(): Erasing | null;
  stopErasing(): void;
}

export function collection(): Collection {
  const docs = db.live({ type: PLAYLIST, limit: 1000 });
  onCleanup(() => docs.close());
  const [problem, setProblem] = signal("");
  const [deleted, setDeleted] = signal<{ name: string; changeSets: number[] } | null>(null);
  const [erasing, setErasing] = signal<Erasing | null>(null);
  const synced = syncs("Track");
  const fail = (e: Error) => setProblem(e.message);
  const save = (id: string, patch: Record<string, unknown>) => {
    setProblem("");
    void db.update(id, patch).catch(fail);
  };
  const setTracks = (p: Playlist, ids: string[]) => save(p.id, { tracks: linksTo(ids) });

  return {
    playlists: () => playlistsOf(docs()),
    ready: docs.ready,
    problem,
    deleted,
    rate: (trackId, rating) => save(trackId, { rating }),
    setCover: (ids, blob) => {
      setProblem("");
      void Promise.all(ids.map((id) => db.update(id, { artwork: { $blob: blob } }))).catch(fail);
    },
    create: async (name, content) => {
      setProblem("");
      try {
        return (await db.put(PLAYLIST, playlistData(name, content))).id;
      } catch (e) {
        fail(e as Error);
        return null;
      }
    },
    rename: (p, name) => save(p.id, { name }),
    // A merge patch keeps what it doesn't mention, so rules taken away are nulled.
    setRule: (p, rule) => save(p.id, { smart: { ...CLEARED, ...rule } }),
    add: (p, ids) => setTracks(p, [...p.tracks, ...ids]),
    removeAt: (p, at) => setTracks(p, removeAt(p.tracks, at)),
    move: (p, from, to) => setTracks(p, move(p.tracks, from, to)),
    remove: (p) => {
      setProblem("");
      db.remove(p.id).then((changeSet) => setDeleted({ name: `“${p.name}”`, changeSets: [changeSet] }), fail);
    },
    deleteTracks: (name, ids) => {
      if (ids.length === 0) return;
      setProblem("");
      void Promise.allSettled(ids.map((id) => db.remove(id))).then((results) => {
        const changeSets = results.flatMap((r) => (r.status === "fulfilled" ? [r.value] : []));
        // What did go can still come back when some of it couldn't.
        if (changeSets.length > 0) setDeleted({ name, changeSets });
        const failed = results.find((r) => r.status === "rejected");
        if (failed) fail(failed.reason as Error);
      });
    },
    restore: () => {
      const d = deleted();
      if (!d) return;
      setDeleted(null);
      void Promise.all(d.changeSets.map((n) => db.undo(n))).catch(fail);
    },
    askErase: (name, trackIds) => {
      const what = trackIds.length === 1 ? "The song and its file are" : "The songs and their files are";
      if (trackIds.length > 0) setErasing({ name, what, ids: trackIds });
    },
    eraseChoice: () => eraseChoice(synced()),
    erasing,
    stopErasing: () => setErasing(null),
  };
}
