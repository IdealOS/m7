// Albums, apart from the widgets so they can be tested on their own.
//
// An album is an `Album` document: a name, its photos as links to `Image`s in
// the album's order (as a `Playlist` holds `Track`s), and maybe a cover, a link
// to one of them. A photo deleted from the library stays linked, and is just
// not shown, so Undo of the delete brings it back in its place.

import type { Doc } from "@idealos/sdk";
import type { Photo } from "./photos.ts";

export const ALBUM = "Album";

export interface Album {
  id: string;
  name: string;
  /** Image ids, in the album's order. */
  photos: string[];
  /** The Image that stands for it, if one was chosen. */
  cover?: string;
}

const linkOf = (v: unknown): string | undefined => {
  const id = typeof v === "object" && v !== null ? (v as { $link?: unknown }).$link : undefined;
  return typeof id === "string" && id !== "" ? id : undefined;
};

/** Lower case, without accents, for sorting names. */
const fold = (s: string) => s.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();

/** An Album document as an album, or null without a name. */
export function albumOf(doc: Doc): Album | null {
  const name = typeof doc.data.name === "string" ? doc.data.name.trim() : "";
  if (name === "") return null;
  const links = Array.isArray(doc.data.photos) ? doc.data.photos : [];
  const a: Album = { id: doc.id, name, photos: links.flatMap((l) => linkOf(l) ?? []) };
  const cover = linkOf(doc.data.cover);
  if (cover) a.cover = cover;
  return a;
}

/** The albums, by name. */
export function albumsOf(docs: readonly Doc[]): Album[] {
  return docs
    .flatMap((d) => albumOf(d) ?? [])
    .sort((a, b) => fold(a.name).localeCompare(fold(b.name)) || (a.id < b.id ? -1 : 1));
}

/** Links to photos, as an album document holds them. */
export function linksTo(ids: readonly string[]): { $link: string }[] {
  return ids.map((id) => ({ $link: id }));
}

/** An album's photos that are still in the library, in its order. */
export function photosIn(a: Album, byId: ReadonlyMap<string, Photo>): Photo[] {
  return a.photos.flatMap((id) => byId.get(id) ?? []);
}

/** The photo that stands for an album: its cover, else its first photo still there. */
export function coverOf(a: Album, byId: ReadonlyMap<string, Photo>): Photo | undefined {
  return (a.cover ? byId.get(a.cover) : undefined) ?? photosIn(a, byId)[0];
}

/** `ids` with `more` added at the end, leaving out ones already there (an album holds a photo once). */
export function added(ids: readonly string[], more: readonly string[]): string[] {
  const have = new Set(ids);
  const next = [...ids];
  for (const id of more) {
    if (!have.has(id)) {
      have.add(id);
      next.push(id);
    }
  }
  return next;
}

/** `ids` without `gone`. */
export function without(ids: readonly string[], gone: readonly string[]): string[] {
  const out = new Set(gone);
  return ids.filter((id) => !out.has(id));
}

/**
 * The photos `moving` moved `by` places among the photos shown (`shown`, in
 * order; others in the album, gone from the library, keep their places). They
 * move together, keeping their order, and stop at either end. The album's ids
 * as they'd be stored, or null when nothing moves.
 */
export function moved(ids: readonly string[], shown: readonly string[], moving: readonly string[], by: number): string[] | null {
  const picked = new Set(moving);
  const order = shown.filter((id) => ids.includes(id));
  const idx = order.flatMap((id, i) => (picked.has(id) ? [i] : []));
  if (idx.length === 0 || by === 0) return null;
  const step = by < 0 ? Math.max(by, -idx[0]) : Math.min(by, order.length - 1 - idx[idx.length - 1]);
  if (step === 0) return null;
  const rest = order.filter((id) => !picked.has(id));
  const block = order.filter((id) => picked.has(id));
  // Where the first of them lands among the others.
  const at = Math.max(0, Math.min(rest.length, idx[0] + step));
  const reordered = [...rest.slice(0, at), ...block, ...rest.slice(at)];
  // Put the shown ones back in the slots shown ones held.
  let k = 0;
  const shownSet = new Set(order);
  return ids.map((id) => (shownSet.has(id) ? reordered[k++] : id));
}

/** `name`, or `name 2`, `name 3`, … whichever isn't taken (ignoring case). */
export function freshName(name: string, taken: readonly string[]): string {
  const have = new Set(taken.map(fold));
  if (!have.has(fold(name))) return name;
  for (let n = 2; ; n++) if (!have.has(fold(`${name} ${n}`))) return `${name} ${n}`;
}

/** The menu of albums to add to: each album's name, then "New album…". */
export const NEW_ALBUM = "New album…";
export function addOptions(albums: readonly Album[]): string[] {
  return [...albums.map((a) => a.name), NEW_ALBUM];
}
