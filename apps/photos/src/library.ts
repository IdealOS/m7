// The library the window's parts share: every `Image` from one live query,
// newest first, which photo is open, and the changes the user makes (a
// favourite, deleting with Undo), each one a database write. The grid and the
// viewer follow the live query, so a photo imported or changed elsewhere shows
// at once.

import { batch, db, memo, onCleanup, signal } from "@idealos/sdk";
import { BACKGROUND_KEY, photoBackground } from "./background.ts";
import { FIELDS, newestFirst, photoOf, stepped, type Photo } from "./photos.ts";

/** How long Undo is offered after a delete, in milliseconds. */
const UNDO_FOR = 10_000;

export interface Library {
  /** Every photo, newest first. */
  photos: () => Photo[];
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
  /** Delete a photo, offering Undo for a while. The viewer moves to the next one. */
  remove(p: Photo): void;
  /** What Undo would bring back ("Deleted 0201y"), or null when there's nothing to undo. */
  undoable: () => string | null;
  undo(): void;
}

export function createLibrary(): Library {
  const docs = db.live({ type: "Image", fields: FIELDS, orderBy: [["taken", "desc"]], limit: 10_000 });
  onCleanup(() => docs.close());
  const photos = memo(() => newestFirst(docs().flatMap((d) => photoOf(d) ?? [])));

  // The open photo by id, so that it stays open as photos come and go around it.
  const [openId, setOpenId] = signal<string | null>(null);
  const viewing = memo(() => {
    const id = openId();
    return id === null ? -1 : photos().findIndex((p) => p.id === id);
  });

  const [problem, setProblem] = signal("");
  const [undoable, setUndoable] = signal<{ text: string; changeSet: number } | null>(null);
  let undoTimer = -1;
  onCleanup(() => clearTimeout(undoTimer));
  const fail = (e: Error) => setProblem(`Couldn't save that: ${e.message}`);

  return {
    photos,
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
    remove: (p) => {
      setProblem("");
      // The viewer goes on to the next photo, or the one before at the end.
      const list = photos();
      const at = list.findIndex((x) => x.id === p.id);
      if (openId() === p.id) setOpenId((list[at + 1] ?? list[at - 1])?.id ?? null);
      db.remove(p.id)
        .then((changeSet) => {
          clearTimeout(undoTimer);
          setUndoable({ text: `Deleted ${p.caption || "a photo"}`, changeSet });
          undoTimer = setTimeout(() => setUndoable(null), UNDO_FOR);
        })
        .catch(fail);
    },
    undoable: () => undoable()?.text ?? null,
    undo: () => {
      const u = undoable();
      if (!u) return;
      batch(() => {
        setUndoable(null);
        setProblem("");
      });
      clearTimeout(undoTimer);
      db.undo(u.changeSet).catch(fail);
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
