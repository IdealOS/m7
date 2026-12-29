// The drawing open, kept with its document: every edit is saved a moment after it's
// made, and what another window or device changes comes in.

import { db, effect, onCleanup, signal, untrack, type Doc } from "@idealos/sdk";
import { edited, type History, joined, redo, start, undo } from "./history.ts";
import { DRAWING, MAX_DATA, patchFor, readDrawing, type Shape } from "./shapes.ts";

/** How long an edit waits for more before it's saved. */
const PAUSE = 400;

export interface Store {
  /** The document, once it's here. */
  doc: () => Doc | undefined;
  shapes: () => readonly Shape[];
  /** One edit. `run` names one that more of the same may join (see `edited`). */
  edit: (now: readonly Shape[], run?: string) => void;
  undo: () => void;
  redo: () => void;
  canUndo: () => boolean;
  canRedo: () => boolean;
  /** Whether there's something db doesn't have yet. */
  unsaved: () => boolean;
  /** Save what isn't. */
  flush: () => Promise<void>;
}

export function store(id: string, onProblem: (text: string) => void): Store {
  const live = db.live({ type: DRAWING, where: { $id: id }, limit: 1 });
  const [history, setHistory] = signal<History>(start([]));
  /** The shapes as db has them. */
  let saved: readonly Shape[] = [];
  /** When db's copy was last changed, that this has seen. */
  let seen = -1;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let saving: Promise<void> | undefined;

  /** Take in db's copy, `base` being the one that edits here since were made to. */
  const take = (doc: Doc, base: readonly Shape[]) => {
    const first = seen < 0;
    if (doc.updated < seen) return;
    seen = doc.updated;
    const theirs = readDrawing(doc.data);
    if (first) {
      saved = theirs;
      return setHistory(start(theirs));
    }
    if (patchFor(base, theirs) === null) {
      saved = base;
      return;
    }
    saved = theirs;
    setHistory(joined(untrack(history), base, theirs));
  };

  effect(() => {
    const doc = live()[0];
    // One that comes while saving may be from before it: the save's answer has all.
    if (doc && !saving) untrack(() => take(doc, saved));
  });

  const save = async () => {
    for (;;) {
      const now = untrack(history).now;
      const patch = patchFor(saved, now);
      if (!patch) return;
      if (JSON.stringify(now).length > MAX_DATA) {
        onProblem("This drawing is too big to save. Undo, or take something out of it.");
        return;
      }
      take(await db.update(id, patch), now);
      onProblem("");
    }
  };
  const flush = (): Promise<void> => {
    if (timer !== undefined) clearTimeout(timer);
    timer = undefined;
    saving ??= save()
      .catch((e: Error) => onProblem(`Couldn't save: ${e.message}`))
      .finally(() => {
        saving = undefined;
      });
    return saving;
  };
  const set = (h: History) => {
    setHistory(h);
    timer ??= setTimeout(() => void flush(), PAUSE);
  };
  onCleanup(() => {
    void flush();
    live.close();
  });

  return {
    doc: () => live()[0],
    shapes: () => history().now,
    edit: (now, run) => set(edited(untrack(history), now, run, Date.now())),
    undo: () => set(undo(untrack(history))),
    redo: () => set(redo(untrack(history))),
    canUndo: () => history().past.length > 0,
    canRedo: () => history().future.length > 0,
    unsaved: () => patchFor(saved, untrack(history).now) !== null,
    flush,
  };
}
