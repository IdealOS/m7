// The drawing open and the edits made to it since, to undo. Each step is the shapes
// as they were: they're never changed in place, so a step costs only what it changed.

import { merged, type Shape } from "./shapes.ts";

export interface History {
  readonly past: readonly (readonly Shape[])[];
  readonly now: readonly Shape[];
  readonly future: readonly (readonly Shape[])[];
  /** What the last edit was, if more like it join it (a slider dragged, words typed). */
  readonly run?: { readonly name: string; readonly at: number };
}

/** The most steps kept. */
const STEPS = 200;
/** How soon the next edit of a run comes, in ms. */
const RUN = 1000;

export function start(shapes: readonly Shape[]): History {
  return { past: [], now: shapes, future: [] };
}

/** An edit: `now` is one step on, or, if `run` names what the last one did and that was
 * just before, part of that step. */
export function edited(h: History, now: readonly Shape[], run?: string, at = 0): History {
  if (now === h.now) return h;
  const joins = run !== undefined && h.run?.name === run && at - h.run.at < RUN;
  return { past: joins ? h.past : [...h.past, h.now].slice(-STEPS), now, future: [], ...(run === undefined ? {} : { run: { name: run, at } }) };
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
export function joined(h: History, base: readonly Shape[], theirs: readonly Shape[]): History {
  const join = (step: readonly Shape[]) => merged(base, step, theirs);
  return { ...h, past: h.past.map(join), now: join(h.now), future: h.future.map(join) };
}

export type Where = "front" | "forward" | "backward" | "back";

/** The shapes named, moved up or down among the rest, keeping their own order. */
export function restacked(all: readonly Shape[], names: readonly string[], where: Where): readonly Shape[] {
  const mine = (s: Shape) => names.includes(s.id);
  const [chosen, rest] = [all.filter(mine), all.filter((s) => !mine(s))];
  if (chosen.length === 0) return all;
  let at = where === "front" ? rest.length : 0;
  if (where === "forward") at = Math.min(rest.length, all.slice(0, all.findLastIndex(mine)).filter((s) => !mine(s)).length + 1);
  if (where === "backward") at = Math.max(0, all.slice(0, all.findIndex(mine)).length - 1);
  const now = [...rest.slice(0, at), ...chosen, ...rest.slice(at)];
  return now.every((s, i) => s === all[i]) ? all : now;
}
