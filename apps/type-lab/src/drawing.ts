// The Editing panel's document: named objects, what the canvas says an edit
// changed, and undo by whole edits.

import type { ObjectChange } from "@idealos/sdk";

/** An object: where it is and how it's transformed, and its path if it has one. */
export interface Item {
  readonly name: string;
  /** What it's a picture of: a copy's is what it was copied from. */
  readonly looks: string;
  readonly x: number;
  readonly y: number;
  readonly w: number;
  readonly h: number;
  readonly scale_x: number;
  readonly scale_y: number;
  readonly rotate: number;
  readonly d: string;
}

export interface History {
  readonly past: readonly (readonly Item[])[];
  readonly now: readonly Item[];
  readonly future: readonly (readonly Item[])[];
}

/** The most steps kept to undo. */
const STEPS = 200;

export function item(name: string, x: number, y: number, w: number, h: number, more: Partial<Item> = {}): Item {
  return { name, looks: name, x, y, w, h, scale_x: 1, scale_y: 1, rotate: 0, d: "", ...more };
}

export function start(items: readonly Item[]): History {
  return { past: [], now: items, future: [] };
}

/** One edit: a step to undo, however many objects it changed. */
export function edited(h: History, changes: readonly ObjectChange[]): History {
  const by = new Map(changes.map((c) => [c.object, c]));
  if (!h.now.some((i) => by.has(i.name))) return h;
  const now = h.now.map((i) => {
    const c = by.get(i.name);
    if (!c) return i;
    const { object: _, ...props } = c;
    return { ...i, ...props };
  });
  return { past: [...h.past, h.now].slice(-STEPS), now, future: [] };
}

/** Copies of objects, put where `changes` say, over the rest: one step to undo.
 * Also returns the copies' names, to select. */
export function duplicated(h: History, changes: readonly ObjectChange[]): { history: History; names: string[] } {
  const now = [...h.now];
  const names: string[] = [];
  // In the order they're drawn, whichever was selected first.
  for (const i of h.now) {
    const c = changes.find((change) => change.object === i.name);
    if (!c) continue;
    const { object: _, ...props } = c;
    const name = freeName(i.looks, now);
    now.push({ ...i, ...props, name });
    names.push(name);
  }
  if (names.length === 0) return { history: h, names };
  return { history: { past: [...h.past, h.now].slice(-STEPS), now, future: [] }, names };
}

/** `note 2`, or the next number that nothing has. */
function freeName(looks: string, taken: readonly Item[]): string {
  for (let n = 2; ; n++) if (!taken.some((i) => i.name === `${looks} ${n}`)) return `${looks} ${n}`;
}

export function undo(h: History): History {
  const last = h.past.at(-1);
  return last ? { past: h.past.slice(0, -1), now: last, future: [h.now, ...h.future] } : h;
}

export function redo(h: History): History {
  const [next, ...future] = h.future;
  return next ? { past: [...h.past, h.now], now: next, future } : h;
}
