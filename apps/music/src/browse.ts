// The column browser over the songs, as in the old iTunes: genres, then the
// artists in the genre picked, then the albums by the artist picked, each with
// All first. Picking in one narrows the ones after it, and the songs. Apart from
// the widgets so it can be tested.

import { fold, sortName, type Track } from "./library.ts";

/** What a browser column lists, and the tracks that are left after it. */
export interface Shelving {
  /** What there is to pick, in order. */
  names: string[];
  /** Which of `names` is picked, or -1 for all. */
  at: number;
  /** The tracks with the name picked; every track with none picked. */
  tracks: Track[];
}

export const genreOf = (t: Track) => t.genre;
export const artistOf = (t: Track) => t.artist ?? t.albumArtist;
export const albumOf = (t: Track) => t.album;

/**
 * The column of `tracks` by `name` (their genre, say), with `picked` picked if
 * it's there: when it isn't (another genre was picked, or a search leaves it
 * out), that's as if nothing were. Names that differ only in case or accents are
 * one, as first spelled. Tracks without one are only in All.
 */
export function shelve(tracks: Track[], name: (t: Track) => string | undefined, picked: string | null): Shelving {
  // Folding is slow for thousands of tracks, but they have few names between them.
  const keys = new Map<string, string>();
  const spelled = new Map<string, string>();
  const keyOf = (t: Track) => {
    const n = name(t);
    if (n === undefined) return undefined;
    let k = keys.get(n);
    if (k === undefined) {
      k = fold(n);
      keys.set(n, k);
      if (!spelled.has(k)) spelled.set(k, n.trim());
    }
    return k;
  };
  for (const t of tracks) keyOf(t);
  const listed = [...spelled]
    .map(([key, text]) => ({ key, text, sort: sortName(text) }))
    .sort((a, b) => (a.sort < b.sort ? -1 : a.sort > b.sort ? 1 : 0));
  const want = picked === null ? null : fold(picked);
  const at = want === null ? -1 : listed.findIndex((x) => x.key === want);
  return { names: listed.map((x) => x.text), at, tracks: at < 0 ? tracks : tracks.filter((t) => keyOf(t) === want) };
}
