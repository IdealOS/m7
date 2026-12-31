// The edit open, kept in one `Markup` document so it's still there when the window next
// opens: saved a moment after each change. Undo goes back only to when it was opened.

import { db, signal, untrack } from "moxonkit";
import { blobOf } from "../../../sdk/src/picture.ts";
import { type Edit, edited, EMPTY, type History, MARKUP, redo, restored, saved, start, undo } from "./edit.ts";

/** How long a change waits for more before it's saved. */
const PAUSE = 400;

/** A small copy of picture `of`, to blur with. */
export interface Small {
  readonly of: string;
  readonly blob: string;
}

export interface Store {
  edit: () => Edit;
  /** One edit. `run` names one that more of the same may join. */
  change: (by: (e: Edit) => Edit, run?: string) => void;
  undo: () => void;
  redo: () => void;
  canUndo: () => boolean;
  canRedo: () => boolean;
  small: () => Small | null;
  setSmall: (s: Small) => Promise<void>;
  /** Keep `blob`, the last picture copied, for as long as it may be pasted from here. */
  keep: (blob: string) => Promise<void>;
  unsaved: () => boolean;
  flush: () => Promise<void>;
}

export async function openStore(onProblem: (text: string) => void): Promise<Store> {
  const [doc] = await db.query({ type: MARKUP, limit: 1 });
  let id = doc?.id;
  const [history, setHistory] = signal<History>(start(doc ? restored(doc.data) : EMPTY));
  const kept = (doc?.data.small ?? {}) as { of?: unknown; blob?: unknown };
  const keptBlob = blobOf(kept.blob);
  const [small, showSmall] = signal<Small | null>(keptBlob && typeof kept.of === "string" ? { of: kept.of, blob: keptBlob } : null);
  /** The edit as db has it. */
  let last = untrack(history).now;
  let timer: ReturnType<typeof setTimeout> | undefined;

  // One write at a time, so the document is made once before it's updated.
  let writing: Promise<void> = Promise.resolve();
  const write = (data: Record<string, unknown>): Promise<void> => {
    const mine = writing.then(async () => {
      if (id) await db.update(id, data);
      else id = (await db.put(MARKUP, data)).id;
    });
    writing = mine.catch(() => {});
    return mine;
  };
  const flush = async () => {
    if (timer !== undefined) clearTimeout(timer);
    timer = undefined;
    const { now } = untrack(history);
    if (now === last) return writing;
    const before = last;
    last = now;
    try {
      await write(saved(now));
    } catch (e) {
      if (last === now) last = before;
      onProblem(`Couldn’t save it: ${(e as Error).message}`);
    }
  };
  const set = (h: History) => {
    setHistory(h);
    timer ??= setTimeout(() => void flush(), PAUSE);
  };
  return {
    edit: () => history().now,
    change: (by, run) => {
      const h = untrack(history);
      set(edited(h, by(h.now), run, Date.now()));
    },
    undo: () => set(undo(untrack(history))),
    redo: () => set(redo(untrack(history))),
    canUndo: () => history().past.length > 0,
    canRedo: () => history().future.length > 0,
    small,
    setSmall: async (s) => {
      await write({ small: { of: s.of, blob: { $blob: s.blob } } });
      showSmall(s);
    },
    keep: (blob) => write({ made: { $blob: blob } }),
    unsaved: () => untrack(history).now !== last,
    flush,
  };
}
