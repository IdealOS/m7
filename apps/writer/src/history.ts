// The writing open and the edits made to it since, to undo. Each step is the paragraphs
// and what's placed on the pages as they were, with what was selected, so undoing puts
// the caret back too.

import { merged as mergedThings } from "../../../sdk/src/shapes.ts";
import { merged, type Paras } from "./model.ts";
import { kept, type Things } from "./placed.ts";

/** All that's in a piece of writing. */
export interface Writing {
  readonly paras: Paras;
  readonly placed: Things;
}
export interface Step extends Writing {
  readonly selection: readonly [number, number];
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

export function start(paras: Paras, placed: Things = []): History {
  return { past: [], now: { paras, placed, selection: [0, 0] }, future: [] };
}
/** An edit: `now` is one step on, or, if `run` names what the last one did and that was
 * just before, part of that step. */
export function edited(h: History, now: Step, run?: string, at = 0): History {
  if (now.paras === h.now.paras && now.placed === h.now.placed) return h;
  const joins = run !== undefined && h.run?.name === run && at - h.run.at < RUN;
  return { past: joins ? h.past : [...h.past, h.now].slice(-STEPS), now, future: [], ...(run === undefined ? {} : { run: { name: run, at } }) };
}
/** The caret moved: no edit, but what's typed next is another one. */
export function selected(h: History, selection: readonly [number, number]): History {
  const [a, c] = h.now.selection;
  if (a === selection[0] && c === selection[1]) return h;
  const { run: _, ...rest } = h;
  return { ...rest, now: { ...h.now, selection } };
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
    const paras = merged(base.paras, s.paras, theirs.paras);
    // A paragraph taken out there may have had something put with it here.
    return { ...s, paras, placed: kept(mergedThings(base.placed, s.placed, theirs.placed), s.paras, paras) };
  };
  return { ...h, past: h.past.map(join), now: join(h.now), future: h.future.map(join) };
}
