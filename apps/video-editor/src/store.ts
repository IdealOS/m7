// The edit of a video, kept as a VideoEdit document of its own, `{video, pieces,
// covers, captions, titles}`, so that it's there when the video is opened again. The Video itself is never changed.

import { db, signal, untrack } from "moxonkit";
import { type Captions, readCaptions } from "./captions.ts";
import { type Covers, readCovers } from "./covers.ts";
import { edited, type History, redo, start, undo } from "./history.ts";
import { type Film, type Pieces, read, whole, written } from "./pieces.ts";
import { parted, readTitles, type Titles } from "./titles.ts";

const EDIT = "VideoEdit";
/** How long an edit waits for more before it's kept, in ms. */
const PAUSE = 400;

export interface Store {
  pieces: () => Pieces;
  covers: () => Covers;
  captions: () => Captions;
  titles: () => Titles;
  edit: (now: Pieces) => void;
  cover: (now: Covers) => void;
  /** Edits of one `run`, as typing is, are undone together. */
  caption: (now: Captions, run?: string) => void;
  /** As well. The pieces are parted where there's a card. */
  entitle: (now: Titles, run?: string) => void;
  /** Have the document refer to `blobs`, which lets this app, and so videod for it, read them. */
  hold: (blobs: readonly string[]) => Promise<void>;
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
  const titles = film.exact ? readTitles(kept?.data.titles, film) : [];
  const [history, setHistory] = signal<History>(start({
    pieces: parted(read(kept?.data.pieces, film) ?? whole(film.frames), titles),
    covers: film.exact ? readCovers(kept?.data.covers, film) : [],
    captions: film.exact ? readCaptions(kept?.data.captions, film) : [],
    titles,
  }));
  let timer: ReturnType<typeof setTimeout> | undefined;
  let saving: Promise<void> = Promise.resolve();
  /** What's kept now, and `more`. One after another: the first makes the document the
   * rest change. */
  const write = (more: Record<string, unknown> = {}): Promise<void> => {
    const done = saving.then(async () => {
      const { pieces, covers, captions, titles } = untrack(history).now;
      const data = { pieces: written(pieces), covers, captions, titles, ...more };
      if (id) await db.update(id, data);
      else id = (await db.put(EDIT, { video, ...data })).id;
    });
    saving = done.catch(() => {});
    return done;
  };
  const save = () => {
    if (timer !== undefined) clearTimeout(timer);
    timer = undefined;
    void write().catch(onProblem);
  };
  const set = (h: History) => {
    if (h === untrack(history)) return;
    setHistory(h);
    timer ??= setTimeout(save, PAUSE);
  };
  return {
    pieces: () => history().now.pieces,
    covers: () => history().now.covers,
    captions: () => history().now.captions,
    titles: () => history().now.titles,
    edit: (pieces) => set(edited(untrack(history), { pieces })),
    cover: (covers) => set(edited(untrack(history), { covers })),
    caption: (captions, run) => set(edited(untrack(history), { captions }, run)),
    entitle: (titles, run) => set(edited(untrack(history), { titles, pieces: parted(untrack(history).now.pieces, titles) }, run)),
    hold: (blobs) => write({ made: blobs.map((b) => ({ $blob: b })) }),
    undo: () => set(undo(untrack(history))),
    redo: () => set(redo(untrack(history))),
    canUndo: () => history().past.length > 0,
    canRedo: () => history().future.length > 0,
    close: () => {
      if (timer !== undefined) save();
    },
  };
}
