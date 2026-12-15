// Changes to a sheet's document, made one at a time. Each is worked out from
// the text as stored when it's made, and can be undone. A drag makes many: they
// are spaced out, the newest replacing one still waiting, and undone as one.

import type { Splice } from "./rules.ts";

/** How often a drag changes the sheet, at most: each time is a change set in the
 * database, and restyles the screen. */
export const PER_SECOND = 20;
/** How long after a drag's last change it's over, in ms. */
export const PAUSE = 500;

export interface Store {
  /** Document `id`'s text now. */
  text(id: string): Promise<string>;
  /** Change it: the change set that did, if there was anything to change. */
  splice(id: string, s: Splice): Promise<number | undefined>;
  /** These change sets are one step to undo. */
  undoable(sets: number[]): void;
  failed(e: Error): void;
}

export type Write = (id: string, key: string, make: (text: string) => Splice | null, dragging?: boolean) => Promise<void>;

export function writer(store: Store): Write {
  let last: Promise<void> = Promise.resolve();
  // The newest change of each key: an older one still waiting isn't made.
  const newest = new Map<string, number>();
  let count = 0;
  // The drag being made: its change sets so far.
  let drag: { key: string; sets: number[] } | null = null;
  let over: ReturnType<typeof setTimeout> | undefined;
  const endDrag = () => {
    if (over !== undefined) clearTimeout(over);
    const sets = drag?.sets;
    drag = null;
    if (sets) store.undoable(sets);
  };

  const change = async (id: string, key: string, make: (text: string) => Splice | null, dragging: boolean) => {
    if (drag && (!dragging || drag.key !== key)) endDrag();
    const text = await store.text(id);
    const s = make(text);
    if (!s || Array.from(text).slice(s.at, s.at + s.del).join("") === s.insert) return;
    const set = await store.splice(id, s);
    if (set === undefined) return;
    if (!dragging) return store.undoable([set]);
    // (The last one's pause may have ended it meanwhile.)
    drag ??= { key, sets: [] };
    drag.sets.push(set);
    if (over !== undefined) clearTimeout(over);
    over = setTimeout(endDrag, PAUSE);
    await new Promise((done) => setTimeout(done, 1000 / PER_SECOND));
  };

  return (id, key, make, dragging = false) => {
    const n = ++count;
    newest.set(key, n);
    last = last
      .then(() => (newest.get(key) === n ? change(id, key, make, dragging) : undefined))
      .catch((e: Error) => store.failed(e));
    return last;
  };
}
