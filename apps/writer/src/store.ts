// The writing open, kept with its document: every edit is saved a moment after it's
// made, and what another window or device changes comes in.

import { db, effect, onCleanup, signal, untrack, type Doc } from "@idealos/sdk";
import { edited, type History, joined, redo, selected, start, type Step, undo } from "./history.ts";
import { MAX_DATA, opening, type Paras, patchFor, readWriting, WRITING } from "./model.ts";

/** How long an edit waits for more before it's saved. */
const PAUSE = 400;

export interface Store {
  /** The document, once it's here. */
  doc: () => Doc | undefined;
  /** Its paragraphs, and what's selected. */
  now: () => Step;
  /** One edit. `run` names one that more of the same may join (see `edited`). */
  edit: (paras: Paras, selection: readonly [number, number], run?: string) => void;
  select: (selection: readonly [number, number]) => void;
  undo: () => void;
  redo: () => void;
  canUndo: () => boolean;
  canRedo: () => boolean;
  /** Whether there's something db doesn't have yet. */
  unsaved: () => boolean;
  /** Save what isn't. */
  flush: () => Promise<void>;
}

/** Keeps `first`, the document as it was when it was opened. */
export function store(first: Doc, onProblem: (text: string) => void): Store {
  const { id } = first;
  const live = db.live({ type: WRITING, where: { $id: id }, limit: 1 });
  /** The paragraphs as db has them. */
  let saved: Paras = readWriting(first.data);
  const [history, setHistory] = signal<History>(start(saved));
  /** When db's copy was last changed, that this has seen. */
  let seen = first.updated;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let saving: Promise<void> | undefined;

  /** Take in db's copy, `base` being the one that edits here since were made to. */
  const take = (doc: Doc, base: Paras) => {
    if (doc.updated < seen) return;
    seen = doc.updated;
    const theirs = readWriting(doc.data);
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
      const now = untrack(history).now.paras;
      const patch = patchFor(saved, now);
      if (!patch) return;
      if (JSON.stringify(now).length > MAX_DATA) {
        onProblem("This is too long to save as one document. Undo, or move some of it to another.");
        return;
      }
      take(await db.update(id, { ...patch, opening: opening(now) }), now);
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
    doc: () => live()[0] ?? first,
    now: () => history().now,
    edit: (paras, selection, run) => set(edited(untrack(history), { paras, selection }, run, Date.now())),
    select: (s) => setHistory(selected(untrack(history), s)),
    undo: () => set(undo(untrack(history))),
    redo: () => set(redo(untrack(history))),
    canUndo: () => history().past.length > 0,
    canRedo: () => history().future.length > 0,
    unsaved: () => patchFor(saved, untrack(history).now.paras) !== null,
    flush,
  };
}
