// The writing open and the edits made to it since, to undo. Each step is the paragraphs
// and what's placed on the pages as they were, with what was selected, so undoing puts
// the caret back too.

import { merged, type Paras } from "./model.ts";
import { mergedTables, type Tables, used, whole } from "./tables.ts";
import { kept, mergedThings, type Things } from "./placed.ts";

/** All that's in a piece of writing. */
export interface Writing {
  readonly paras: Paras;
  readonly placed: Things;
  /** How its tables look, by their ids. What's in them is in `paras`. */
  readonly tables: Tables;
  /** How many pages it has, if no text flows on them: there's only what's placed, and the
   * paragraphs are kept but not shown. */
  readonly sheets?: number | undefined;
}
export interface Step extends Writing {
  /** What's selected in the text. */
  readonly selection: readonly [number, number];
  /** The text box being typed in, and what's selected in that. */
  readonly box?: { readonly id: string; readonly selection: readonly [number, number] } | undefined;
}
export interface History {
  readonly past: readonly Step[];
  readonly now: Step;
  readonly future: readonly Step[];
  /** What the last edit was, if more like it join it (words typed, a colour dragged). */
  readonly run?: { readonly name: string; readonly at: number };
}

/** The most steps kept. */
const STEPS = 200;
/** How soon the next edit of a run comes, in ms. */
const RUN = 1000;

export function start(paras: Paras, placed: Things = [], sheets?: number, tables: Tables = {}): History {
  return { past: [], now: { paras, placed, sheets, tables, selection: [0, 0] }, future: [] };
}
/** An edit: `now` is one step on, or, if `run` names what the last one did and that was
 * just before, part of that step. */
export function edited(h: History, now: Step, run?: string, at = 0): History {
  if (now.paras === h.now.paras && now.placed === h.now.placed && now.sheets === h.now.sheets && now.tables === h.now.tables) return h;
  const joins = run !== undefined && h.run?.name === run && at - h.run.at < RUN;
  return { past: joins ? h.past : [...h.past, h.now].slice(-STEPS), now, future: [], ...(run === undefined ? {} : { run: { name: run, at } }) };
}
/** The caret moved: no edit, but what's typed next is another one. */
export function selected(h: History, to: Partial<Pick<Step, "selection" | "box">>): History {
  const now = { ...h.now, ...to };
  const at = (s: Step) => [...s.selection, s.box?.id, ...(s.box?.selection ?? [])].join();
  if (at(now) === at(h.now)) return h;
  const { run: _, ...rest } = h;
  return { ...rest, now };
}
export function undo(h: History): History {
  const last = h.past.at(-1);
  return last ? { past: h.past.slice(0, -1), now: last, future: [h.now, ...h.future] } : h;
}
export function redo(h: History): History {
  const [next, ...future] = h.future;
  return next ? { past: [...h.past, h.now], now: next, future } : h;
}
/** What was changed elsewhere, `base` into `theirs`, taken into every step: undoing goes
 * back over what was done here, and leaves that be. */
export function joined(h: History, base: Writing, theirs: Writing): History {
  const join = (s: Step): Step => {
    const both = merged(base.paras, s.paras, theirs.paras);
    const tables = used(both, mergedTables(base.tables, s.tables, theirs.tables));
    const paras = whole(both, tables);
    // A paragraph taken out there may have had something put with it here.
    const sheets = s.sheets === base.sheets ? theirs.sheets : s.sheets;
    return { ...s, paras, tables, sheets, placed: kept(mergedThings(base.placed, s.placed, theirs.placed), s.paras, paras) };
  };
  return { ...h, past: h.past.map(join), now: join(h.now), future: h.future.map(join) };
}
