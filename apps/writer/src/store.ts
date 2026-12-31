// The writing open, kept with its document: every edit is saved a moment after it's
// made, and what another window or device changes comes in.

import { db, effect, onCleanup, signal, untrack, type Doc } from "moxonkit";
import { edited, type History, joined, redo, selected, start, type Step, undo, type Writing } from "./history.ts";
import { type Fields, MAX_DATA, opening, patchFor, readWriting, WRITING } from "./model.ts";
import { readTables, tablesPatch, used, whole } from "./tables.ts";
import { boxesIn, placedPatch, readPlaced, readSheets } from "./placed.ts";

/** How long an edit waits for more before it's saved. */
const PAUSE = 400;

const read = (data: Fields): Writing => ({ paras: readWriting(data), tables: readTables(data.tables), placed: readPlaced(data), sheets: readSheets(data.sheets) });
const patch = (was: Writing, now: Writing): Fields | null => {
  const [text, things] = [patchFor(was.paras, now.paras), placedPatch(was.placed, now.placed)];
  const tables = tablesPatch(was.tables, used(now.paras, now.tables));
  const sheets = was.sheets === now.sheets ? null : { sheets: now.sheets ?? null };
  return text || things || tables || sheets ? { ...text, ...things, ...tables, ...sheets } : null;
};

export interface Store {
  /** The document, once it's here. */
  doc: () => Doc | undefined;
  /** Its paragraphs, what's on its pages, and what's selected. */
  now: () => Step;
  /** One edit, of what's given. `run` names one that more of the same may join (see
   * `edited`). */
  edit: (to: Partial<Step>, run?: string) => void;
  select: (to: Partial<Pick<Step, "selection" | "box">>) => void;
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
  /** The writing as db has it, which may be a table with cells missing. */
  let saved = read(first.data);
  const [history, setHistory] = signal<History>(start(whole(saved.paras, saved.tables), saved.placed, saved.sheets, saved.tables));
  /** When db's copy was last changed, that this has seen. */
  let seen = first.updated;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let saving: Promise<void> | undefined;

  /** Take in db's copy, `base` being the one that edits here since were made to. */
  const take = (doc: Doc, base: Writing) => {
    if (doc.updated < seen) return;
    seen = doc.updated;
    const theirs = read(doc.data);
    if (patch(base, theirs) === null) {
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
      const { paras, placed, sheets, tables } = untrack(history).now;
      const now = { paras, placed, sheets, tables };
      const change = patch(saved, now);
      if (!change) return;
      if (JSON.stringify(now).length > MAX_DATA) {
        onProblem("This is too long to save as one document. Undo, or move some of it to another.");
        return;
      }
      take(await db.update(id, { ...change, opening: opening([...(sheets === undefined ? paras : []), ...boxesIn(placed).flatMap((t) => t.paras)]) }), now);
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
    edit: (to, run) => set(edited(untrack(history), { ...untrack(history).now, ...to }, run, Date.now())),
    select: (s) => setHistory(selected(untrack(history), s)),
    undo: () => set(undo(untrack(history))),
    redo: () => set(redo(untrack(history))),
    canUndo: () => history().past.length > 0,
    canRedo: () => history().future.length > 0,
    unsaved: () => patch(saved, untrack(history).now) !== null,
    flush,
  };
}
