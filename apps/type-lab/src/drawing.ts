// The Editing panel's document: named objects, what the canvas says an edit
// changed, and undo by whole edits.

import type { ObjectChange } from "@idealos/sdk";

/** An object: where it is and how it's transformed, and its path if it has one. */
export interface Item {
  readonly name: string;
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
  return { name, x, y, w, h, scale_x: 1, scale_y: 1, rotate: 0, d: "", ...more };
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

export function undo(h: History): History {
  const last = h.past.at(-1);
  return last ? { past: h.past.slice(0, -1), now: last, future: [h.now, ...h.future] } : h;
}

export function redo(h: History): History {
  const [next, ...future] = h.future;
  return next ? { past: [...h.past, h.now], now: next, future } : h;
}
