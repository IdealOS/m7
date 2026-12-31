// Undo: the edits made, each with what it changed and where it was made. Undoing one puts
// back only what it changed, so what's come in from elsewhere since stays.

import type { Area } from "./address.ts";
import type { BookChange, Tab } from "./book.ts";
import { type Change, type Lines, PARTS } from "./sheet.ts";

export interface Edit {
  readonly change: BookChange;
  /** The sheet it was made on, and what was selected there. */
  readonly tab: string;
  readonly area: Area;
  /** The rows or columns it put in or took out there, if it did. */
  readonly lines?: Lines | undefined;
  /** Edits one after another with the same name are undone as one (a colour being chosen). */
  readonly run?: string | undefined;
}
export interface History {
  readonly past: readonly Edit[];
  readonly future: readonly Edit[];
}

/** How many edits can be undone. */
const DEEP = 200;

export const start: History = { past: [], future: [] };

/** `a` and then `b`, as one change to a sheet. */
function both(a: Change, b: Change): Change {
  const out: { -readonly [P in keyof Change]: Change[P] } = {};
  for (const part of PARTS) {
    const all = new Map(a[part]);
    for (const [name, [before, after]] of b[part] ?? []) all.set(name, [all.has(name) ? all.get(name)![0] : before, after]);
    if (all.size) out[part] = all;
  }
  return out;
}

/** `a` and then `b`, as one change. */
export function joined(a: BookChange, b: BookChange): BookChange {
  const tabs = new Map<string, readonly [Tab | undefined, Tab | undefined]>(a.tabs);
  for (const [id, [before, after]] of b.tabs) tabs.set(id, [tabs.has(id) ? tabs.get(id)![0] : before, after]);
  const sheets = new Map(a.sheets);
  for (const [id, change] of b.sheets) sheets.set(id, both(sheets.get(id) ?? {}, change));
  return { tabs, sheets };
}

export function edited(h: History, e: Edit): History {
  const last = h.past.at(-1);
  if (last && e.run !== undefined && last.run === e.run) return { past: [...h.past.slice(0, -1), { ...last, change: joined(last.change, e.change) }], future: [] };
  return { past: [...h.past, e].slice(-DEEP), future: [] };
}
/** The edit to take back, and the history once it is. */
export function undone(h: History): [Edit, History] | null {
  const e = h.past.at(-1);
  return e ? [e, { past: h.past.slice(0, -1), future: [e, ...h.future] }] : null;
}
export function redone(h: History): [Edit, History] | null {
  const e = h.future[0];
  // One that's done again isn't added to by the next of its run.
  return e ? [e, { past: [...h.past, { ...e, run: undefined }], future: h.future.slice(1) }] : null;
}
