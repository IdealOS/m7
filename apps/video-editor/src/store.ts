// The edit of a video, kept as a VideoEdit document of its own, `{video, pieces}`, so
// that it's there when the video is opened again. The Video itself is never changed.

import { db, signal, untrack } from "moxonkit";
import { edited, type History, redo, start, undo } from "./history.ts";
import { type Film, type Pieces, read, whole, written } from "./pieces.ts";

const EDIT = "VideoEdit";
/** How long an edit waits for more before it's kept, in ms. */
const PAUSE = 400;

export interface Store {
  pieces: () => Pieces;
  edit: (now: Pieces) => void;
  undo: () => void;
  redo: () => void;
  canUndo: () => boolean;
  canRedo: () => boolean;
  /** Keep what isn't yet. */
  close: () => void;
}

/** The edit of `video`, whose cut points are `film`'s. */
export async function store(video: string, film: Film, onProblem: (e: Error) => void): Promise<Store> {
  const kept = (await db.query({ type: EDIT, where: { video }, orderBy: [["$updated", "desc"]], limit: 1 }))[0];
  let id = kept?.id;
  const [history, setHistory] = signal<History>(start(read(kept?.data.pieces, film) ?? whole(film.frames)));
  let timer: ReturnType<typeof setTimeout> | undefined;
  let saving = Promise.resolve();
  const save = () => {
    if (timer !== undefined) clearTimeout(timer);
    timer = undefined;
    // One after another: the first makes the document the rest change.
    saving = saving
      .then(async () => {
        const pieces = written(untrack(history).now);
        if (id) await db.update(id, { pieces });
        else id = (await db.put(EDIT, { video, pieces })).id;
      })
      .catch(onProblem);
  };
  const set = (h: History) => {
    if (h === untrack(history)) return;
    setHistory(h);
    timer ??= setTimeout(save, PAUSE);
  };
  return {
    pieces: () => history().now,
    edit: (now) => set(edited(untrack(history), now)),
    undo: () => set(undo(untrack(history))),
    redo: () => set(redo(untrack(history))),
    canUndo: () => history().past.length > 0,
    canRedo: () => history().future.length > 0,
    close: () => {
      if (timer !== undefined) save();
    },
  };
}
