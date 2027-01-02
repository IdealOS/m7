// The library the window's parts share: every `Image` from one live query,
// newest first, and every `Album` from another; which album is open (its
// photos, in its order, are then what the grid and viewer show), which photo
// is open, which are picked, and the changes the user makes (a favourite,
// deleting, every change to an album), each one a database write with Undo.
// The grid and the viewer follow the live queries, so a photo imported or
// changed elsewhere shows at once.

import { batch, countText, db, memo, onCleanup, signal, syncs, type Erasing } from "moxonkit";
import { added, ALBUM, albumsOf, freshName, linksTo, moved, photosIn, without, type Album } from "./albums.ts";
import { BACKGROUND_KEY, photoBackground } from "./background.ts";
import { FIELDS, newestFirst, photoOf, stepped, turned, type Photo } from "./photos.ts";

/** How long Undo is offered after a change, in milliseconds. */
const UNDO_FOR = 10_000;

export interface Library {
  /** The photos shown: an open album's in its order, else every photo, newest first. */
  photos: () => Photo[];
  /** Every photo in the library, newest first. */
  all: () => Photo[];
  /** The albums, by name. */
  albums: () => Album[];
  /** The open album, if one is. */
  album: () => Album | undefined;
  /** Show album `id`'s photos, or the whole library (null). */
  openAlbum(id: string | null): void;
  /** Make an album of `photos` (ids) and open it; resolves to its id. */
  createAlbum(name: string, photos: readonly string[]): Promise<string | null>;
  renameAlbum(a: Album, name: string): void;
  deleteAlbum(a: Album): void;
  /** Add photos (ids) to an album, after the ones it has; each is in it once. */
  addTo(a: Album, photos: readonly string[]): void;
  /** Take photos (ids) out of an album; they stay in the library. */
  removeFrom(a: Album, photos: readonly string[]): void;
  /** Move photos (ids) `by` places (earlier is -1) in an album, together. */
  move(a: Album, photos: readonly string[], by: number): void;
  setCover(a: Album, photo: string): void;

  /** Which photos are picked (ids), for adding to an album and the like. */
  picked: () => ReadonlySet<string>;
  /** Whether a click picks a photo rather than opening it. */
  picking: () => boolean;
  setPicking(on: boolean): void;
  togglePick(id: string): void;
  clearPicks(): void;

  /** Whether the first result has arrived. */
  ready: () => boolean;
  /** Why the last change failed, or "". */
  problem: () => string;

  /** The open photo's place in `photos`, or -1 when none is open. */
  viewing: () => number;
  /** The open photo. */
  current: () => Photo | undefined;
  open(index: number): void;
  close(): void;
  /** Open the photo `by` places on (newer is -1), staying within the library. */
  step(by: number): void;

  setFavorite(p: Photo, on: boolean): void;
  /** Turn a photo `by` quarter turns clockwise (-1 is a quarter left), offering Undo. */
  turn(p: Photo, by: number): void;
  /** Delete photos, offering Undo for a while. The viewer moves to the next one. */
  remove(photos: readonly Photo[]): void;
  /** Photos sync, so deleting one reaches the user's other devices. */
  synced: () => boolean;
  /** Ask whether to delete photos for good, which the SDK's `eraseDialog` does. */
  askErase(photos: readonly Photo[]): void;
  /** What's being asked about, if anything. */
  erasing: () => Erasing | null;
  stopErasing(): void;
  /** Photos (ids) are about to go: the viewer moves on from one, and none stays picked. */
  letGo(ids: readonly string[]): void;
  /** What Undo would bring back ("Deleted 0201y"), or null when there's nothing to undo. */
  undoable: () => string | null;
  undo(): void;
}

export function createLibrary(): Library {
  const docs = db.live({ type: "Image", fields: FIELDS, orderBy: [["taken", "desc"]], limit: 10_000 });
  onCleanup(() => docs.close());
  const all = memo(() => newestFirst(docs().flatMap((d) => photoOf(d) ?? [])));
  const byId = memo(() => new Map(all().map((p) => [p.id, p] as const)));
  const albumDocs = db.live({ type: ALBUM, limit: 1000 });
  onCleanup(() => albumDocs.close());
  const albums = memo(() => albumsOf(albumDocs()));
  const [albumId, setAlbumId] = signal<string | null>(null);
  const album = memo(() => {
    const id = albumId();
    return id === null ? undefined : albums().find((a) => a.id === id);
  });
  const photos = memo(() => {
    const a = album();
    return a ? photosIn(a, byId()) : all();
  });
  const [picked, setPicked] = signal<ReadonlySet<string>>(new Set());
  const [picking, setPicking] = signal(false);

  // The open photo by id, so that it stays open as photos come and go around it.
  const [openId, setOpenId] = signal<string | null>(null);
  const viewing = memo(() => {
    const id = openId();
    return id === null ? -1 : photos().findIndex((p) => p.id === id);
  });

  const [problem, setProblem] = signal("");
  const [undoable, setUndoable] = signal<{ text: string; changeSets: readonly number[] } | null>(null);
  const [erasing, setErasing] = signal<Erasing | null>(null);
  const synced = syncs("Image");
  let undoTimer = -1;
  onCleanup(() => clearTimeout(undoTimer));
  const fail = (e: Error) => setProblem(`Couldn't save that: ${e.message}`);
  /** Offer Undo of change sets `changeSets`, saying `text`, for a while. */
  const offer = (text: string, ...changeSets: number[]) => {
    clearTimeout(undoTimer);
    setUndoable({ text, changeSets });
    undoTimer = setTimeout(() => setUndoable(null), UNDO_FOR);
  };
  /** The change set of a document's latest change, which its Undo reverts. */
  const latest = async (id: string) => {
    const versions = await db.history(id);
    const last = versions[versions.length - 1];
    if (!last) throw new Error("it has no history");
    return last.change_set;
  };
  /** Change album `a` by `patch`, offering Undo as `text`. */
  const change = (a: Album, patch: Record<string, unknown>, text: string) => {
    setProblem("");
    db.update(a.id, patch)
      .then(() => latest(a.id))
      .then((cs) => offer(text, cs))
      .catch(fail);
  };
  const count = (n: number) => (n === 1 ? "a photo" : countText(n, "photo", "photos"));
  /** What to call photos being deleted. */
  const nameOf = (ps: readonly Photo[]) => (ps.length === 1 && ps[0]!.caption ? `“${ps[0]!.caption}”` : count(ps.length));
  const letGo = (ids: readonly string[]) => {
    // The viewer goes on to the next photo that stays, or the one before at the end.
    const open = openId();
    const list = photos();
    const at = list.findIndex((p) => p.id === open);
    const stays = (p: Photo) => !ids.includes(p.id);
    batch(() => {
      if (open !== null && ids.includes(open)) {
        setOpenId((list.slice(at + 1).find(stays) ?? list.slice(0, Math.max(0, at)).findLast(stays))?.id ?? null);
      }
      if (ids.some((id) => picked().has(id))) setPicked(new Set([...picked()].filter((id) => !ids.includes(id))));
    });
  };

  return {
    photos,
    all,
    albums,
    album,
    openAlbum: (id) =>
      batch(() => {
        setAlbumId(id);
        setOpenId(null);
        setPicked(new Set());
      }),
    createAlbum: async (name, ids) => {
      setProblem("");
      try {
        const named = freshName(name.trim() || "New album", albums().map((a) => a.name));
        const doc = await db.put(ALBUM, { name: named, photos: linksTo(ids) });
        offer(`Made “${named}”`, await latest(doc.id));
        batch(() => {
          setAlbumId(doc.id);
          setPicked(new Set());
          setPicking(false);
        });
        return doc.id;
      } catch (e) {
        fail(e as Error);
        return null;
      }
    },
    renameAlbum: (a, name) => {
      const named = name.trim();
      if (named === "" || named === a.name) return;
      const taken = albums().filter((x) => x.id !== a.id).map((x) => x.name);
      change(a, { name: freshName(named, taken) }, `Renamed “${a.name}”`);
    },
    deleteAlbum: (a) => {
      setProblem("");
      if (albumId() === a.id) setAlbumId(null);
      db.remove(a.id)
        .then((cs) => offer(`Deleted “${a.name}”`, cs))
        .catch(fail);
    },
    addTo: (a, ids) => {
      const next = added(a.photos, ids);
      if (next.length === a.photos.length) return;
      change(a, { photos: linksTo(next) }, `Added ${count(next.length - a.photos.length)} to “${a.name}”`);
    },
    removeFrom: (a, ids) => {
      const next = without(a.photos, ids);
      if (next.length === a.photos.length) return;
      const patch: Record<string, unknown> = { photos: linksTo(next) };
      if (a.cover && ids.includes(a.cover)) patch.cover = null;
      setPicked(new Set());
      // Taken out of the album shown, the open photo gives way to the next one.
      const open = openId();
      if (open !== null && album()?.id === a.id && ids.includes(open)) {
        const left = photos().filter((p) => p.id === open || !ids.includes(p.id));
        const at = left.findIndex((p) => p.id === open);
        setOpenId((left[at + 1] ?? left[at - 1])?.id ?? null);
      }
      change(a, patch, `Took ${count(a.photos.length - next.length)} out of “${a.name}”`);
    },
    move: (a, ids, by) => {
      const shown = album()?.id === a.id ? photos().map((p) => p.id) : a.photos;
      const next = moved(a.photos, shown, ids, by);
      if (next) change(a, { photos: linksTo(next) }, `Moved ${count(ids.length)} in “${a.name}”`);
    },
    setCover: (a, id) => {
      if (a.cover !== id) change(a, { cover: { $link: id } }, `Changed the cover of “${a.name}”`);
    },
    picked,
    picking,
    setPicking: (on) =>
      batch(() => {
        setPicking(on);
        if (!on) setPicked(new Set());
      }),
    togglePick: (id) => {
      const next = new Set(picked());
      if (next.has(id)) next.delete(id);
      else next.add(id);
      setPicked(next);
    },
    clearPicks: () => setPicked(new Set()),
    ready: () => docs.ready(),
    problem: () => problem() || (docs.error() ? `Couldn't read the photos: ${docs.error()!.message}` : ""),
    viewing,
    current: () => photos()[viewing()],
    open: (index) => setOpenId(photos()[index]?.id ?? null),
    close: () => setOpenId(null),
    step: (by) => {
      const at = viewing();
      if (at < 0) return;
      setOpenId(photos()[stepped(at, by, photos().length)]?.id ?? null);
    },
    setFavorite: (p, on) => {
      setProblem("");
      db.update(p.id, { favorite: on ? true : null }).catch(fail);
    },
    turn: (p, by) => {
      setProblem("");
      const turn = turned(p.turn ?? 0, by);
      db.update(p.id, { turn: turn === 0 ? null : turn })
        .then(() => latest(p.id))
        .then((cs) => offer(by < 0 ? "Turned left" : "Turned right", cs))
        .catch(fail);
    },
    remove: (ps) => {
      if (ps.length === 0) return;
      setProblem("");
      letGo(ps.map((p) => p.id));
      void Promise.allSettled(ps.map((p) => db.remove(p.id))).then((results) => {
        const went = ps.filter((_, i) => results[i]!.status === "fulfilled");
        const sets = results.flatMap((r) => (r.status === "fulfilled" ? [r.value] : []));
        const files = went.length === 1 ? "Its file is" : "Their files are";
        // What did go can still come back when some of it couldn't.
        if (went.length > 0) offer(`Deleted ${nameOf(went)}${synced() ? ` on all your devices. ${files} kept, so you can undo this.` : ""}`, ...sets);
        const failed = results.find((r) => r.status === "rejected");
        if (failed) fail(failed.reason as Error);
      });
    },
    synced,
    askErase: (ps) => {
      const what = ps.length === 1 ? "The photo and its file are" : "The photos and their files are";
      if (ps.length > 0) setErasing({ name: ps.length === 1 && !ps[0]!.caption ? "this photo" : nameOf(ps), what, ids: ps.map((p) => p.id) });
    },
    erasing,
    stopErasing: () => setErasing(null),
    letGo,
    undoable: () => undoable()?.text ?? null,
    undo: () => {
      const u = undoable();
      if (!u) return;
      batch(() => {
        setUndoable(null);
        setProblem("");
      });
      clearTimeout(undoTimer);
      Promise.all(u.changeSets.map((n) => db.undo(n))).catch(fail);
    },
  };
}

/** Make the photo in blob `blob` the desktop's background. */
export async function setAsBackground(blob: string): Promise<void> {
  const value = photoBackground(blob);
  const [doc] = await db.query({ type: "Setting", where: { key: BACKGROUND_KEY }, limit: 1 });
  if (doc) await db.update(doc.id, { value });
  else await db.put("Setting", { key: BACKGROUND_KEY, value });
}
