// A window's edit, kept in a `Markup` document of its own so it's still there when it's
// next opened: saved a moment after each change. Undo goes back only to when it was opened.

import { db, signal, untrack, type Doc } from "moxonkit";
import { blobOf } from "../../../sdk/src/picture.ts";
import { type Edit, edited, EMPTY, type History, MARKUP, redo, restored, saved, start, undo, worked } from "./edit.ts";

/** How long a change waits for more before it's saved. */
const PAUSE = 400;

/** A small copy of picture `of`, to blur with. */
export interface Small {
  readonly of: string;
  readonly blob: string;
}

/** What a window starts with: an edit as it was left, a new one, or nothing. */
export type Source = { readonly doc: Doc } | { readonly edit: Edit } | null;

export interface Store {
  /** The document it's kept in, once there is one. */
  id: () => string | undefined;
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
  /** The window was closed: a picture nothing was done to isn't kept here. */
  leave: () => Promise<void>;
}

export async function openStore(source: Source, onProblem: (text: string) => void): Promise<Store> {
  const doc = source && "doc" in source ? source.doc : undefined;
  const [id, setId] = signal(doc?.id);
  const [history, setHistory] = signal<History>(start(doc ? restored(doc.data) : source && "edit" in source ? source.edit : EMPTY));
  const kept = (doc?.data.small ?? {}) as { of?: unknown; blob?: unknown };
  const keptBlob = blobOf(kept.blob);
  const [small, showSmall] = signal<Small | null>(keptBlob && typeof kept.of === "string" ? { of: kept.of, blob: keptBlob } : null);
  /** The edit as db has it. */
  let last = doc ? untrack(history).now : EMPTY;
  /** Whether the document holds a picture that was copied from here, which may yet be pasted. */
  let copied = doc?.data.made !== undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;

  // One write at a time, so the document is made once before it's updated.
  let writing: Promise<void> = Promise.resolve();
  const write = (data: Record<string, unknown>): Promise<void> => {
    const mine = writing.then(async () => {
      const has = untrack(id);
      if (has) await db.update(has, data);
      else setId((await db.put(MARKUP, data)).id);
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
  // Kept from the start, so it's there again after a restart.
  if (untrack(history).now !== last) await flush();
  return {
    id,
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
    keep: async (blob) => {
      await write({ made: { $blob: blob } });
      copied = true;
    },
    unsaved: () => untrack(history).now !== last,
    flush,
    leave: async () => {
      await writing;
      const left = untrack(id);
      if (left === undefined || copied || worked(untrack(history).now)) return;
      await db.remove(left).catch((e: Error) => console.error("Markup couldn't tidy up after a window:", e.message));
    },
  };
}
