// What Markup makes of a picture: the part of it that's kept, and the marks drawn over
// it. Everything is in the picture's own pixels, upright, whatever the crop, so cropping
// again moves nothing. Opening another picture is an edit too, so it can be undone.

import { blobOf, type Picture, positive } from "../../../sdk/src/picture.ts";
import { readShape, round, type Shape } from "../../../sdk/src/shapes.ts";
import type { Box } from "../../../sdk/src/svg.ts";

/** A shape, or with `blur` a rect that shows what's under it blurred. */
export type Mark = Shape & { readonly blur?: true };

export interface Edit {
  readonly picture: Picture | null;
  /** What the picture is called in Photos, if anything. */
  readonly name: string;
  /** The part that's kept, in whole pixels. */
  readonly crop: Box;
  readonly marks: readonly Mark[];
}

export const EMPTY: Edit = { picture: null, name: "", crop: { x: 0, y: 0, w: 1, h: 1 }, marks: [] };
/** The document an edit is kept in. */
export const MARKUP = "Markup";
/** The longest side of a picture that can be saved, as `exportCanvas` has it. */
export const MOST_PX = 4096;
/** The smallest crop, a side. */
export const LEAST_CROP = 8;

export const opened = (picture: Picture, name = ""): Edit => ({ picture, name, crop: whole(picture), marks: [] });
export const whole = (p: Picture): Box => ({ x: 0, y: 0, w: p.w, h: p.h });

/** Whether anything has been done to the picture: marks on it, or some of it cut off. */
export function worked(e: Edit): boolean {
  const { picture: p, crop: c } = e;
  return p !== null && (e.marks.length > 0 || c.w !== p.w || c.h !== p.h);
}
export const samePicture = (a: Picture | null, b: Picture | null): boolean => a !== null && b !== null && a.blob === b.blob && a.turn === b.turn;

/** How many of its pixels make one of an ordinary screen's, about: line widths and words
 * are this much larger on a big picture, to look the same on it. */
export const grain = (p: Picture | null): number => Math.max(1, (p ? Math.max(p.w, p.h) : 0) / 1400);

// --- Undo ---------------------------------------------------------------------------

export interface History {
  readonly past: readonly Edit[];
  readonly now: Edit;
  readonly future: readonly Edit[];
  /** What the last step was, if more like it join it (words typed). */
  readonly run?: { readonly name: string; readonly at: number };
}

const STEPS = 200;
/** How soon the next edit of a run comes, in ms. */
const RUN = 1000;

export const start = (now: Edit): History => ({ past: [], now, future: [] });

export function edited(h: History, now: Edit, run?: string, at = 0): History {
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

// --- Cropping -----------------------------------------------------------------------

/** What a drag that starts at a point takes hold of: edges, the whole crop, or a new one. */
export type Hold = { readonly kind: "edges"; readonly left?: true; readonly right?: true; readonly top?: true; readonly bottom?: true } | { readonly kind: "move" } | { readonly kind: "new" };

/** What's at `x`, `y` of crop `c`, `near` being how close to an edge is on it. */
export function holdAt(c: Box, x: number, y: number, near: number, p: Picture): Hold {
  const within = x > c.x - near && x < c.x + c.w + near && y > c.y - near && y < c.y + c.h + near;
  if (!within) return { kind: "new" };
  // Of two edges close together, the nearer.
  const [l, r, t, b] = [Math.abs(x - c.x), Math.abs(x - c.x - c.w), Math.abs(y - c.y), Math.abs(y - c.y - c.h)];
  const hold = {
    ...(l < near && l <= r ? { left: true as const } : r < near ? { right: true as const } : {}),
    ...(t < near && t <= b ? { top: true as const } : b < near ? { bottom: true as const } : {}),
  };
  if (Object.keys(hold).length > 0) return { kind: "edges", ...hold };
  // All of it can't be moved: a drag in it draws the part to keep.
  return c.w >= p.w && c.h >= p.h ? { kind: "new" } : { kind: "move" };
}

const clamp = (v: number, least: number, most: number) => Math.min(most, Math.max(least, v));

/** Crop `c` once a drag that took `hold` has gone from one point to another, kept in the
 * picture and to whole pixels. */
export function cropped(c: Box, hold: Hold, from: readonly [number, number], to: readonly [number, number], p: Picture): Box {
  const [dx, dy] = [to[0] - from[0], to[1] - from[1]];
  if (hold.kind === "move") return { ...c, x: Math.round(clamp(c.x + dx, 0, p.w - c.w)), y: Math.round(clamp(c.y + dy, 0, p.h - c.h)) };
  /** From `a` to `b` in order, at least `LEAST_CROP` apart if there's room. */
  const span = (a: number, b: number, most: number): [number, number] => {
    const least = Math.min(LEAST_CROP, most);
    const [lo, hi] = [Math.round(clamp(Math.min(a, b), 0, most)), Math.round(clamp(Math.max(a, b), 0, most))];
    if (hi - lo >= least) return [lo, hi - lo];
    return [Math.min(lo, most - least), least];
  };
  if (hold.kind === "new") {
    const [[x, w], [y, h]] = [span(from[0], to[0], p.w), span(from[1], to[1], p.h)];
    return { x, y, w, h };
  }
  const [x, w] = span(c.x + (hold.left ? dx : 0), c.x + c.w + (hold.right ? dx : 0), p.w);
  const [y, h] = span(c.y + (hold.top ? dy : 0), c.y + c.h + (hold.bottom ? dy : 0), p.h);
  return { x, y, w, h };
}

/** All of a square `reach` past `p` each way but `c`, as path data from its top left. */
export function around(c: Box, p: Picture, reach: number): Box & { d: string } {
  const [w, h] = [p.w + reach * 2, p.h + reach * 2];
  const [x, y] = [c.x + reach, c.y + reach];
  return { x: -reach, y: -reach, w, h, d: `M0 0H${w}V${h}H0ZM${x} ${y}V${y + c.h}H${x + c.w}V${y}Z` };
}

// --- Blurring -----------------------------------------------------------------------

/** How small a copy of the picture to blur with: a pixel of it is about as large as a
 * line of words, so nothing can be read from it. */
export function smallOf(p: Picture): { w: number; h: number } {
  const block = 14 * grain(p);
  return { w: Math.max(1, Math.round(p.w / block)), h: Math.max(1, Math.round(p.h / block)) };
}

// --- Documents ----------------------------------------------------------------------

type Fields = Record<string, unknown>;
const fieldsOf = (v: unknown): Fields => (typeof v === "object" && v !== null ? (v as Fields) : {});

/** The edit in a document's data, as `saved` wrote it. */
export function restored(data: Fields): Edit {
  const p = fieldsOf(data.picture);
  const [blob, w, h] = [blobOf(p.blob), positive(p.w), positive(p.h)];
  if (!blob || !w || !h) return EMPTY;
  const picture: Picture = { blob, w, h, turn: typeof p.turn === "number" ? ((Math.round(p.turn) % 4) + 4) % 4 : 0 };
  const c = fieldsOf(data.crop);
  const number = (v: unknown, usual: number) => (typeof v === "number" && Number.isFinite(v) ? v : usual);
  const [x, y] = [clamp(Math.round(number(c.x, 0)), 0, w - 1), clamp(Math.round(number(c.y, 0)), 0, h - 1)];
  const crop = { x, y, w: clamp(Math.round(number(c.w, w)), 1, w - x), h: clamp(Math.round(number(c.h, h)), 1, h - y) };
  const marks = (Array.isArray(data.marks) ? data.marks : []).flatMap((m: unknown): Mark[] => {
    const f = fieldsOf(m);
    const shape = readShape(String(f.id), m);
    return shape ? [f.blur === true ? { ...shape, blur: true } : shape] : [];
  });
  return { picture, name: typeof data.name === "string" ? data.name : "", crop, marks };
}

/** `e` as a document's data. Naming the picture's blob keeps db from deleting it. */
export function saved(e: Edit): Fields {
  const { picture: p } = e;
  return { picture: p && { blob: { $blob: p.blob }, w: p.w, h: p.h, turn: p.turn }, name: e.name, crop: { ...e.crop }, marks: e.marks.map((m) => ({ ...m })) };
}

/** What a saved one is called in Photos. */
export const captionOf = (e: Edit): string => (e.name ? `${e.name.replace(/ \(marked up\)$/, "")} (marked up)` : "");

/** A blurred mark stays upright: what shows in it isn't turned with it. */
export const upright = (m: Mark): Mark => (m.blur && m.rotate ? { ...m, rotate: 0 } : m);

/** `m` a little further on, for a copy. */
export const beside = (m: Mark, by: number): Mark => ({ ...m, x: round(m.x + by), y: round(m.y + by) });
