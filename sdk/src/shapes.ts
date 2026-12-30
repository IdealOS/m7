// Shapes that can be put on a canvas or a page: each with its place, turn and look. What
// the canvas's edits do to them, and how a document keeps them by id, so edits of two of
// them on two devices both stay. Draw and Writer have them.

import { type Box, mapPath, parsePath, pathBox, pathData, type Seg, type SvgNode } from "./svg.ts";
import type { ObjectChange } from "./ui.ts";

export type Point = readonly [number, number];

/** `rect`, `ellipse` and `path` have a fill, a line and words in them. `text` is words
 * alone. `image` is a picture. `group` holds `parts`. `art` is a piece of an SVG file
 * that's none of these (something clipped, masked or slanted), shown as it came. */
export type Kind = "rect" | "ellipse" | "path" | "text" | "image" | "group" | "art";
const KINDS: readonly Kind[] = ["rect", "ellipse", "path", "text", "image", "group", "art"];

export type Dash = "solid" | "dashed" | "dotted";
export type Arrow = "none" | "end" | "both";
export type Align = "left" | "center" | "right";

export interface Shape {
  readonly id: string;
  readonly kind: Kind;
  /** Its box before it's turned, in the drawing (in the group, for a part of one). */
  readonly x: number;
  readonly y: number;
  readonly w: number;
  readonly h: number;
  /** Degrees clockwise, about its middle. */
  readonly rotate?: number;
  readonly opacity?: number;
  /** `none`, a colour or a CSS gradient; for text, unused. */
  readonly fill?: string;
  readonly stroke?: string;
  readonly strokeWidth?: number;
  readonly dash?: Dash;
  /** A rect's corners. */
  readonly radius?: number;
  /** A path's data, from its box's top left. */
  readonly d?: string;
  /** Arrowheads on an open path's ends. */
  readonly arrow?: Arrow;
  /** Which parts of a path that crosses itself are filled, if not all. */
  readonly rule?: "evenodd";
  readonly cap?: "butt" | "round" | "square";
  readonly join?: "miter" | "round" | "bevel";
  /** The words of a text, or in a shape. */
  readonly text?: string;
  readonly textSize?: number;
  readonly textColor?: string;
  readonly bold?: boolean;
  readonly align?: Align;
  /** A text that's as wide as its words, not wrapped to a width the user chose. */
  readonly auto?: boolean;
  readonly blob?: { readonly $blob: string };
  /** What a group holds, at the size it was made; `w0` and `h0` are that size, and
   * its box says how far it's scaled since. */
  readonly parts?: readonly Shape[];
  readonly node?: SvgNode;
  readonly w0?: number;
  readonly h0?: number;
}

/** The thinnest a box gets: a flat line's still has room to be scaled. */
export const LEAST = 1;
/** Text's row, in its size, as the compositor lays labels out. */
export const ROW = 1.3;
export const TEXT_SIZE = 24;
/** Room between a shape's edge and the words in it. */
export const INSET = 10;

export function round(v: number): number {
  const r = Math.round(v * 1000) / 1000;
  return r === 0 ? 0 : r;
}

/** A name for a new shape that no other device picks too. */
export function newId(): string {
  let id = "";
  while (id.length < 10) id += Math.floor(Math.random() * 36).toString(36);
  return id;
}

export function turned([x, y]: Point, degrees: number): Point {
  const a = (degrees * Math.PI) / 180;
  return [x * Math.cos(a) - y * Math.sin(a), x * Math.sin(a) + y * Math.cos(a)];
}

export function centre(s: Pick<Shape, "x" | "y" | "w" | "h">): Point {
  return [s.x + s.w / 2, s.y + s.h / 2];
}

// --- Words ------------------------------------------------------------------------

const NARROW = new Set(Array.from("iljtfrI.,:;'|!()[] "));
const WIDE = new Set(Array.from("mwMW@%"));

/** About how wide a line of text is. The compositor measures it for real, and doesn't
 * tell apps, so this errs on the wide side: a box a little loose wraps nothing. */
export function lineWidth(line: string, size: number, bold = false): number {
  let ems = 0;
  for (const c of line) ems += NARROW.has(c) ? 0.36 : WIDE.has(c) ? 0.96 : /[A-Z0-9]/.test(c) ? 0.72 : (c.codePointAt(0) ?? 0) > 0x2e7f ? 1.1 : 0.62;
  return ems * size * (bold ? 1.07 : 1);
}

/** `text` in the rows it takes in `width`, by the same reckoning. */
export function wrap(text: string, size: number, width: number, bold = false): string[] {
  return text.split("\n").flatMap((line) => {
    const rows = [""];
    for (const word of line.split(/(?<= )/)) {
      const now = rows.at(-1)!;
      if (now !== "" && lineWidth(now + word.trimEnd(), size, bold) > width) rows.push(word);
      else rows[rows.length - 1] = now + word;
    }
    return rows;
  });
}

/** A text's box, fitted to its words: both ways if it's `auto`, else its height. It
 * stays where it is by its top edge, and by the side it's aligned to. */
export function fitText(s: Shape): Shape {
  if (s.kind !== "text") return s;
  const [size, text] = [s.textSize ?? TEXT_SIZE, s.text ?? ""];
  const w = s.auto ? Math.max(size, ...text.split("\n").map((l) => lineWidth(l, size, s.bold))) : s.w;
  const h = wrap(text, size, s.auto ? Infinity : w, s.bold).length * size * ROW;
  const spare = s.w - w;
  const left = s.align === "right" ? spare : s.align === "center" ? spare / 2 : 0;
  return boxed(s, { x: left, y: 0, w, h });
}

/** `s` with its box made `to`, a box in its own space (from its top left, before it's
 * turned), so what's drawn there stays put though its middle, which it turns about,
 * has moved. */
function boxed(s: Shape, to: Box): Shape {
  const by = turned([to.x + to.w / 2 - s.w / 2, to.y + to.h / 2 - s.h / 2], s.rotate ?? 0);
  const [cx, cy] = centre(s);
  return { ...s, x: round(cx + by[0] - to.w / 2), y: round(cy + by[1] - to.h / 2), w: round(to.w), h: round(to.h) };
}

// --- Shapes as paths --------------------------------------------------------------

/** How far a cubic's handles go to draw a quarter circle. */
const KAPPA = 0.5522847498;

function rectSegs(w: number, h: number, radius: number): Seg[] {
  const r = Math.min(Math.max(0, radius), w / 2, h / 2);
  if (r === 0) return [{ to: "M", p: [0, 0] }, { to: "L", p: [w, 0] }, { to: "L", p: [w, h] }, { to: "L", p: [0, h] }, { to: "Z" }];
  const k = r * (1 - KAPPA);
  return [
    { to: "M", p: [r, 0] },
    { to: "L", p: [w - r, 0] },
    { to: "C", a: [w - k, 0], b: [w, k], p: [w, r] },
    { to: "L", p: [w, h - r] },
    { to: "C", a: [w, h - k], b: [w - k, h], p: [w - r, h] },
    { to: "L", p: [r, h] },
    { to: "C", a: [k, h], b: [0, h - k], p: [0, h - r] },
    { to: "L", p: [0, r] },
    { to: "C", a: [0, k], b: [k, 0], p: [r, 0] },
    { to: "Z" },
  ];
}

function ellipseSegs(w: number, h: number): Seg[] {
  const [rx, ry] = [w / 2, h / 2];
  const [kx, ky] = [rx * KAPPA, ry * KAPPA];
  return [
    { to: "M", p: [rx, 0] },
    { to: "C", a: [rx + kx, 0], b: [w, ry - ky], p: [w, ry] },
    { to: "C", a: [w, ry + ky], b: [rx + kx, h], p: [rx, h] },
    { to: "C", a: [rx - kx, h], b: [0, ry + ky], p: [0, ry] },
    { to: "C", a: [0, ry - ky], b: [rx - kx, 0], p: [rx, 0] },
    { to: "Z" },
  ];
}

/** The path data that draws a shape, from its box's top left; "" if it isn't one. */
export function outline(s: Shape): string {
  if (s.kind === "rect") return pathData(rectSegs(s.w, s.h, s.radius ?? 0));
  if (s.kind === "ellipse") return pathData(ellipseSegs(s.w, s.h));
  return s.kind === "path" ? (s.d ?? "") : "";
}

/** Dash lengths for a line this wide. */
export function dashes(dash: Dash | undefined, width: number): number[] {
  if (dash === "dashed") return [width * 4, width * 3];
  // No length with a round end is a dot.
  if (dash === "dotted") return [0, width * 2.2];
  return [];
}

/** Whether a path has ends, for arrowheads. */
export function open(d: string): boolean {
  return d !== "" && !/z/i.test(d);
}

/** The arrowheads at a path's ends, as path data ("" for none). */
export function heads(s: Shape): string {
  if (s.kind !== "path" || !s.arrow || s.arrow === "none" || !open(s.d ?? "")) return "";
  const segs = parsePath(s.d ?? "").filter((g): g is Exclude<Seg, { to: "Z" }> => g.to !== "Z");
  const points = segs.flatMap((g): Point[] => (g.to === "C" ? [g.a, g.b, g.p] : [g.p]));
  const size = 7 + (s.strokeWidth ?? 1) * 2.5;
  const head = (path: readonly Point[]): string => {
    const tip = path[0];
    // The way the line comes in: from the first point that isn't the tip itself.
    const from = tip && path.find((p) => Math.hypot(p[0] - tip[0], p[1] - tip[1]) > 0.01);
    if (!tip || !from) return "";
    const back = Math.atan2(from[1] - tip[1], from[0] - tip[0]);
    const barb = (by: number) => `${round(tip[0] + size * Math.cos(back + by))} ${round(tip[1] + size * Math.sin(back + by))}`;
    return `M${barb(0.5)}L${round(tip[0])} ${round(tip[1])}L${barb(-0.5)}`;
  };
  return head([...points].reverse()) + (s.arrow === "both" ? head(points) : "");
}

/** A path shape from data in the drawing's own coordinates; null for one that's nothing. */
export function pathShape(d: string, look: Partial<Shape>): Shape | null {
  const segs = parsePath(d);
  const box = segs.length > 1 ? pathBox(segs) : null;
  if (!box) return null;
  const moved = pathData(mapPath([1, 0, 0, 1, -box.x, -box.y], segs));
  return { ...look, id: newId(), kind: "path", d: moved, x: round(box.x), y: round(box.y), w: Math.max(LEAST, round(box.w)), h: Math.max(LEAST, round(box.h)) };
}

// --- The canvas's edits -----------------------------------------------------------

/**
 * `s` as an edit on the canvas left it. The canvas scales an object by a transform;
 * here that goes into the shape itself, so its line is as wide as before and its
 * corners as round. A path whose points moved gets a new box round them, and a rect or
 * an ellipse becomes a path.
 */
export function changed(s: Shape, c: Omit<ObjectChange, "object">): Shape {
  let next: Shape = { ...s, x: c.x ?? s.x, y: c.y ?? s.y };
  if (c.rotate !== undefined) next = { ...next, rotate: round(((c.rotate % 360) + 360) % 360) };
  if (c.d !== undefined) next = reshaped(next, c.d);
  const [sx, sy] = [Math.abs(c.scale_x ?? 1), Math.abs(c.scale_y ?? 1)];
  return sx === 1 && sy === 1 ? next : scaled(next, sx, sy);
}

function reshaped(s: Shape, d: string): Shape {
  const segs = parsePath(d);
  const box = pathBox(segs);
  if (!box) return s;
  const { radius: _, ...rest } = s;
  const moved = boxed(rest, { ...box, w: Math.max(LEAST, box.w), h: Math.max(LEAST, box.h) });
  return { ...moved, kind: "path", d: pathData(mapPath([1, 0, 0, 1, -box.x, -box.y], segs)) };
}

/** `s` made `sx` as wide and `sy` as tall about its middle. */
export function scaled(s: Shape, sx: number, sy: number): Shape {
  const [cx, cy] = centre(s);
  const [w, h] = [Math.max(LEAST, s.w * sx), Math.max(LEAST, s.h * sy)];
  const next: Shape = { ...s, x: round(cx - w / 2), y: round(cy - h / 2), w: round(w), h: round(h) };
  if (s.kind === "path") return { ...next, d: pathData(mapPath([sx, 0, 0, sy, 0, 0], parsePath(s.d ?? ""))) };
  if (s.kind !== "text") return next;
  // Pulled by a side it wraps to a new width; by its height, its letters grow.
  const size = Math.round(Math.max(4, (s.textSize ?? TEXT_SIZE) * sy) * 10) / 10;
  return fitText({ ...next, textSize: size, auto: s.auto && Math.abs(sx - sy) < 0.01 });
}

export function moved(s: Shape, dx: number, dy: number): Shape {
  return { ...s, x: round(s.x + dx), y: round(s.y + dy) };
}

/** The upright box round a shape as it's drawn, turned and all (not its line's width). */
export function bounds(shapes: readonly Shape[]): Box | null {
  const xs: number[] = [];
  const ys: number[] = [];
  for (const s of shapes) {
    const [cx, cy] = centre(s);
    for (const [dx, dy] of [[-1, -1], [1, -1], [1, 1], [-1, 1]] as const) {
      const [x, y] = turned([(dx * s.w) / 2, (dy * s.h) / 2], s.rotate ?? 0);
      xs.push(cx + x);
      ys.push(cy + y);
    }
  }
  if (xs.length === 0) return null;
  const [x, y] = [Math.min(...xs), Math.min(...ys)];
  return { x: round(x), y: round(y), w: round(Math.max(...xs) - x), h: round(Math.max(...ys) - y) };
}

// --- Groups -----------------------------------------------------------------------

/** One group of `parts`, which are in the drawing's coordinates. */
export function grouped(parts: readonly Shape[]): Shape | null {
  const box = bounds(parts);
  if (!box || parts.length === 0) return null;
  const [w, h] = [Math.max(LEAST, box.w), Math.max(LEAST, box.h)];
  return { id: newId(), kind: "group", x: box.x, y: box.y, w, h, w0: w, h0: h, parts: parts.map((p) => moved(p, -box.x, -box.y)) };
}

/** What a group holds, back in the drawing where the group showed it. A part that's
 * turned in a group stretched one way can't be slanted, so it's only near. */
export function ungrouped(g: Shape): Shape[] {
  if (g.kind !== "group") return [g];
  const [sx, sy] = [g.w / (g.w0 ?? g.w), g.h / (g.h0 ?? g.h)];
  const [cx, cy] = centre(g);
  return (g.parts ?? []).map((p) => {
    const [px, py] = centre(p);
    const at = turned([px * sx - g.w / 2, py * sy - g.h / 2], g.rotate ?? 0);
    const a = ((p.rotate ?? 0) * Math.PI) / 180;
    // How much its own two ways are stretched.
    const along = Math.hypot(Math.cos(a) * sx, Math.sin(a) * sy);
    const across = Math.hypot(Math.sin(a) * sx, Math.cos(a) * sy);
    const big = scaled(p, along, across);
    const out: Shape = { ...big, id: newId(), x: round(cx + at[0] - big.w / 2), y: round(cy + at[1] - big.h / 2) };
    const rotate = round(((p.rotate ?? 0) + (g.rotate ?? 0)) % 360);
    const opacity = (p.opacity ?? 1) * (g.opacity ?? 1);
    const k = Math.sqrt(sx * sy);
    return {
      ...out,
      ...(rotate !== 0 || p.rotate !== undefined ? { rotate } : {}),
      ...(opacity < 1 ? { opacity: round(opacity) } : {}),
      ...(p.strokeWidth !== undefined ? { strokeWidth: round(p.strokeWidth * k) } : {}),
    };
  });
}

/** `s` with `look` given to it, and to all that's in it if it's a group. */
export function styled(s: Shape, look: Partial<Shape>): Shape {
  if (s.kind === "group") {
    const { opacity, ...inner } = look;
    const next = Object.keys(inner).length > 0 ? { ...s, parts: s.parts?.map((p) => styled(p, inner)) } : s;
    return opacity === undefined ? next : { ...next, opacity };
  }
  return fitText({ ...s, ...look });
}

/** A copy, with names of its own all through. */
export function copied(s: Shape): Shape {
  return { ...s, id: newId(), ...(s.parts ? { parts: s.parts.map(copied) } : {}) };
}

// --- The document -----------------------------------------------------------------

const NUMBERS = ["x", "y", "w", "h", "rotate", "opacity", "strokeWidth", "radius", "textSize", "w0", "h0"] as const;
const STRINGS = ["fill", "stroke", "d", "text", "textColor"] as const;
const CHOICES = {
  dash: ["solid", "dashed", "dotted"],
  arrow: ["none", "end", "both"],
  rule: ["evenodd"],
  cap: ["butt", "round", "square"],
  join: ["miter", "round", "bevel"],
  align: ["left", "center", "right"],
} as const;

type Fields = Record<string, unknown>;

/** A shape as a document has it, or null if it isn't one that can be shown. */
export function readShape(id: string, value: unknown, depth = 0): Shape | null {
  if (typeof value !== "object" || value === null || depth > 20) return null;
  const v = value as Fields;
  if (!KINDS.includes(v.kind as Kind)) return null;
  const out: Fields = { id, kind: v.kind };
  for (const k of NUMBERS) if (typeof v[k] === "number" && Number.isFinite(v[k])) out[k] = v[k];
  for (const k of STRINGS) if (typeof v[k] === "string") out[k] = v[k];
  for (const [k, all] of Object.entries(CHOICES)) if ((all as readonly unknown[]).includes(v[k])) out[k] = v[k];
  for (const k of ["bold", "auto"]) if (typeof v[k] === "boolean") out[k] = v[k];
  for (const k of ["x", "y", "w", "h"]) if (out[k] === undefined) return null;
  for (const k of ["w", "h", "w0", "h0"]) if (typeof out[k] === "number") out[k] = Math.max(LEAST, out[k]);
  if (v.kind === "image") {
    const hash = (v.blob as Fields | undefined)?.$blob;
    if (typeof hash !== "string") return null;
    out.blob = { $blob: hash };
  }
  if (v.kind === "group") {
    if (!Array.isArray(v.parts)) return null;
    out.parts = v.parts.map((p: unknown) => readShape(String((p as Fields | null)?.id ?? newId()), p, depth + 1)).filter((p) => p !== null);
  }
  if (v.kind === "art") {
    if (typeof v.node !== "object" || v.node === null) return null;
    out.node = v.node;
  }
  return out as unknown as Shape;
}

/** Whether two values of a document are the same, whatever order their fields are in. */
function same(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null || Array.isArray(a) !== Array.isArray(b)) return false;
  const [x, y] = [a as Fields, b as Fields];
  return [...new Set([...Object.keys(x), ...Object.keys(y)])].every((k) => same(x[k], y[k]));
}

const isFields = (v: unknown): v is Fields => typeof v === "object" && v !== null && !Array.isArray(v);

function fields(s: { readonly id: string }): Fields {
  const { id: _, ...rest } = s;
  return Object.fromEntries(Object.entries(rest).filter(([, v]) => v !== undefined));
}

/** What to merge into a document that keeps things by id, in an order, for `was` to be
 * `now`: only what differs. `things` has a null for each that's gone. */
export function patched<T extends { readonly id: string }>(was: readonly T[], now: readonly T[]): { things?: Fields; order?: string[] } {
  const before = new Map(was.map((s) => [s.id, s]));
  const after = new Set(now.map((s) => s.id));
  const things: Fields = {};
  for (const s of was) if (!after.has(s.id)) things[s.id] = null;
  for (const s of now) {
    const old = before.get(s.id);
    if (old === s) continue;
    if (!old) {
      things[s.id] = fields(s);
      continue;
    }
    const [a, b] = [fields(old), fields(s)];
    const diff: Fields = {};
    for (const k of new Set([...Object.keys(a), ...Object.keys(b)])) {
      if (same(a[k], b[k])) continue;
      const [from, to] = [a[k], b[k]];
      // Merged into the one there: what it no longer says has to go.
      diff[k] = isFields(from) && isFields(to) ? { ...Object.fromEntries(Object.keys(from).map((x) => [x, null])), ...to } : (to ?? null);
    }
    if (Object.keys(diff).length > 0) things[s.id] = diff;
  }
  const order = now.map((s) => s.id);
  const moved = order.length !== was.length || order.some((id, i) => id !== was[i]?.id);
  return { ...(Object.keys(things).length > 0 ? { things } : {}), ...(moved ? { order } : {}) };
}

/** `mine`, edited here from `base`, with what `theirs`, edited elsewhere from it, changed
 * too. One both changed is as it is here. */
export function merged<T extends { readonly id: string }>(base: readonly T[], mine: readonly T[], theirs: readonly T[]): readonly T[] {
  const by = (list: readonly T[]) => new Map(list.map((s) => [s.id, s]));
  const [b, m, t] = [by(base), by(mine), by(theirs)];
  const ids = (list: readonly T[]) => list.map((s) => s.id);
  const restacked = ids(mine).join() !== ids(base).join();
  const order = new Set([...ids(restacked ? mine : theirs), ...ids(theirs), ...ids(mine)]);
  return [...order].map((id) => (m.get(id) === b.get(id) ? t.get(id) : m.get(id))).filter((s) => s !== undefined);
}

export type Where = "front" | "forward" | "backward" | "back";

/** Those named, moved up or down among the rest, keeping their own order. */
export function restacked<T extends { readonly id: string }>(all: readonly T[], names: readonly string[], where: Where): readonly T[] {
  const mine = (s: T) => names.includes(s.id);
  const [chosen, rest] = [all.filter(mine), all.filter((s) => !mine(s))];
  if (chosen.length === 0) return all;
  let at = where === "front" ? rest.length : 0;
  if (where === "forward") at = Math.min(rest.length, all.slice(0, all.findLastIndex(mine)).filter((s) => !mine(s)).length + 1);
  if (where === "backward") at = Math.max(0, all.slice(0, all.findIndex(mine)).length - 1);
  const now = [...rest.slice(0, at), ...chosen, ...rest.slice(at)];
  return now.every((s, i) => s === all[i]) ? all : now;
}

export type Side = "left" | "centre" | "right" | "top" | "middle" | "bottom";

/** `s` moved so that its `side` is where box `to`'s is. */
export function aligned(s: Shape, side: Side, to: Box): Shape {
  const b = bounds([s]);
  if (!b) return s;
  switch (side) {
    case "left": return moved(s, to.x - b.x, 0);
    case "centre": return moved(s, to.x + to.w / 2 - b.x - b.w / 2, 0);
    case "right": return moved(s, to.x + to.w - b.x - b.w, 0);
    case "top": return moved(s, 0, to.y - b.y);
    case "middle": return moved(s, 0, to.y + to.h / 2 - b.y - b.h / 2);
    case "bottom": return moved(s, 0, to.y + to.h - b.y - b.h);
  }
}
