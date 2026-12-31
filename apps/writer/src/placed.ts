// Things placed on a page rather than in the text: pictures, shapes and boxes of text (a
// rectangle with paragraphs of its own), each kept from
// the paragraph it goes with or the page it stays on, behind the words or in front.
// They're in the order they're drawn, and like paragraphs, never changed in place.

import type { Avoid, ObjectChange, Pin, PlaceOn } from "moxonkit";
import { changed, LEAST, merged as mergedShapes, newId, patched, readShape, round, type Shape } from "../../../sdk/src/shapes.ts";
import { asData, but, type Fields, merged, para as newPara, type Paras, patchFor, readWriting, textOf } from "./model.ts";

export type Wrap = "apart" | "around";

export interface Placed extends Shape {
  readonly on: Pin;
  readonly behind?: boolean;
  /** What the text does about it: stops above it and goes on below, or goes beside it
   * too, or without, runs straight on. */
  readonly wrap?: Wrap;
  /** A text box's own: always one at least, and no pictures. Its box is as tall as they
   * need, or as `h` if that's more. */
  readonly paras?: Paras;
}
export type Things = readonly Placed[];

const KINDS: readonly Shape["kind"][] = ["rect", "ellipse", "path", "image"];
/** The last page something may be put on. */
const LAST_PAGE = 999;

export const NEW = ["Rectangle", "Ellipse", "Line", "Arrow"] as const;
export type NewShape = (typeof NEW)[number];

/** A new shape, in the middle of paper `across` wide, `down` from what it's pinned to. */
export function made(what: NewShape, on: Pin, across: number, down = 0): Placed {
  const look = { stroke: "#1a4f8b", strokeWidth: 2 };
  const line = what === "Line" || what === "Arrow";
  const [w, h] = line ? [200, LEAST] : [180, 110];
  const at = { id: newId(), x: round((across - w) / 2), y: down + (line ? 20 : 0), w, h, on };
  if (line) return { ...at, ...look, kind: "path", d: `M0 0L${w} 0`, fill: "none", ...(what === "Arrow" ? { arrow: "end" as const } : {}) };
  return { ...at, ...look, kind: what === "Rectangle" ? "rect" : "ellipse", fill: "#dbe9f6" };
}

/** A picture `w` by `h`, likewise. */
export function placedPicture(blob: string, w: number, h: number, on: Pin, x: number, down = 0): Placed {
  return { id: newId(), kind: "image", x: round(x), y: down, w: round(w), h: round(h), blob: { $blob: blob }, on };
}

/** An empty text box, likewise. */
export function textBox(on: Pin, across: number, down = 0): Placed {
  const w = 220;
  return { id: newId(), kind: "rect", x: round((across - w) / 2), y: down, w, h: 36, fill: "#ffffff", stroke: "#7a8594", strokeWidth: 1, on, paras: [newPara()] };
}

/** `bits` as a text box can have them: it has no pictures, and no pages to break. */
export const boxable = (bits: Paras): Paras => bits.filter((p) => !p.picture).map((p) => (p.break || p.section ? but(p, ["break", "section"]) : p));
/** The text boxes among `things`. */
export const boxesIn = (things: Things): readonly (Placed & { readonly paras: Paras })[] => things.filter((t): t is Placed & { readonly paras: Paras } => t.paras !== undefined);

/** `t` pinned to where it could be, `on`, without moving: to a page if `page`, else to
 * the paragraph it's by. */
export function pinnedTo(t: Placed, on: PlaceOn, paras: Paras, page: boolean): Placed {
  const para = paras[Math.min(on.para, paras.length - 1)];
  if (page || !para) return { ...t, x: round(t.x - on.page_x), y: round(t.y - on.page_y), on: { page: Math.min(on.page, LAST_PAGE) } };
  return { ...t, x: round(t.x - on.para_x), y: round(t.y - on.para_y), on: { para: para.id } };
}

/** `t` as an edit on the page left it. What goes with the text goes with what it's by now,
 * and what stays on a page is on the one it's been taken to. */
export function dropped(t: Placed, c: ObjectChange, paras: Paras): Placed {
  const now = changed(t, c) as Placed;
  return c.on ? pinnedTo(now, c.on, paras, "page" in t.on) : now;
}

/**
 * `things` after an edit of the text from `was` to `now`: what went with a paragraph
 * that's gone goes with the one before it, or else after. Where a paragraph was pushed
 * down by a return at its start, what went with it is still with its words.
 */
export function kept(things: Things, was: Paras, now: Paras): Things {
  if (was === now || !things.some((t) => "para" in t.on)) return things;
  const before = new Map(was.map((p, i) => [p.id, i]));
  const after = new Map(now.map((p, i) => [p.id, i]));
  const to = (id: string): string => {
    const [i, k] = [before.get(id), after.get(id)];
    if (k !== undefined) {
      const next = now[k + 1];
      const pushed = i !== undefined && next && !before.has(next.id) && textOf(now[k]!) === "" && textOf(was[i]!) !== "" && textOf(next) === textOf(was[i]!);
      return pushed ? next.id : id;
    }
    if (i === undefined) return id;
    const near = was.slice(0, i).findLast((p) => after.has(p.id)) ?? was.slice(i + 1).find((p) => after.has(p.id)) ?? now[0];
    return near?.id ?? id;
  };
  let any = false;
  const out = things.map((t) => {
    if (!("para" in t.on)) return t;
    const para = to(t.on.para);
    if (para === t.on.para) return t;
    any = true;
    return { ...t, on: { para } };
  });
  return any ? out : things;
}

/** The paragraphs something goes with. */
export const anchors = (things: Things): ReadonlySet<string> => new Set(things.flatMap((t) => ("para" in t.on ? [t.on.para] : [])));
/** How many pages there have to be for what's on them. */
export const pagesFor = (things: Things): number => things.reduce((n, t) => ("page" in t.on ? Math.max(n, t.on.page + 1) : n), 1);

/** How much further than its edge the text stays from something. */
const SPARE = 8;
/** The room the text leaves for `t`: the upright box round it, however it's turned. */
export function roomFor(t: Placed): Avoid {
  const turn = ((t.rotate ?? 0) * Math.PI) / 180;
  const [sin, cos] = [Math.abs(Math.sin(turn)), Math.abs(Math.cos(turn))];
  const more = (t.stroke && t.stroke !== "none" ? (t.strokeWidth ?? 1) / 2 : 0) + SPARE;
  const [across, down] = [(t.w * cos + t.h * sin) / 2 + more, (t.w * sin + t.h * cos) / 2 + more];
  const room = { object: t.id, on: t.on, y: round(t.y + t.h / 2 - down), h: round(down * 2) };
  return t.wrap === "around" ? { ...room, x: round(t.x + t.w / 2 - across), w: round(across * 2) } : room;
}

/** `things` for pages with no text: each stays on its page where it is, `at` saying where
 * the paragraphs they went with are. Those that were behind the text are still the lowest, and those it made room for have
 * it again if the text comes back. */
export function unflowed(things: Things, at: Readonly<Record<string, { page: number; y: number }>>): Things {
  const lowest = [...things.filter((t) => t.behind), ...things.filter((t) => !t.behind)];
  return lowest.map(({ behind: _, ...t }) => {
    if ("page" in t.on) return t;
    const p = at[t.on.para];
    return { ...t, y: round(t.y + (p?.y ?? 0)), on: { page: p?.page ?? 0 } };
  });
}
/** `things` with a new page after page `after`, or before the first (-1). */
export const pageAdded = (things: Things, after: number): Things => things.map((t) => ("page" in t.on && t.on.page > after ? { ...t, on: { page: t.on.page + 1 } } : t));
/** `things` without page `page` and what's on it. */
export const pageRemoved = (things: Things, page: number): Things =>
  things.filter((t) => !("page" in t.on) || t.on.page !== page).map((t) => ("page" in t.on && t.on.page > page ? { ...t, on: { page: t.on.page - 1 } } : t));

// --- Keeping ---------------------------------------------------------------------------

function readOne(id: string, v: unknown): Placed | null {
  const s = readShape(id, v);
  if (!s || !KINDS.includes(s.kind)) return null;
  const { on, behind, wrap, blocks, order } = v as Fields;
  const to = (typeof on === "object" && on !== null ? on : {}) as Fields;
  const page = typeof to.page === "number" && Number.isFinite(to.page) ? Math.max(0, Math.min(LAST_PAGE, Math.round(to.page))) : 0;
  return { ...s, on: typeof to.para === "string" ? { para: to.para } : { page }, ...(behind === true ? { behind } : {}), ...(wrap === "apart" || wrap === "around" ? { wrap } : {}), ...(s.kind === "rect" && blocks !== undefined ? { paras: readBox({ blocks, order }) } : {}) };
}
function readBox(data: Fields): Paras {
  const paras = boxable(readWriting(data));
  return paras.length > 0 ? paras : [newPara({ id: "first" })];
}
/** A Writing document's placed things, `{placed: {id: thing}, stack: [id]}`, the bottom one
 * first. One the stack doesn't list is on top. */
export function readPlaced(data: Fields): Things {
  const all = (typeof data.placed === "object" && data.placed !== null ? data.placed : {}) as Fields;
  const listed = Array.isArray(data.stack) ? data.stack.filter((id): id is string => typeof id === "string") : [];
  const ids = [...new Set([...listed, ...Object.keys(all).sort()])];
  return ids.map((id) => (Object.hasOwn(all, id) ? readOne(id, all[id]) : null)).filter((t) => t !== null);
}
/** A document's `sheets`: how many pages it has, if it's one with no flowing text. */
export function readSheets(v: unknown): number | undefined {
  return typeof v === "number" && Number.isFinite(v) ? Math.max(1, Math.min(LAST_PAGE + 1, Math.round(v))) : undefined;
}

const bare = (t: Placed): Placed => {
  if (!t.paras) return t;
  const { paras: _, ...rest } = t;
  return rest;
};
/** Where a thing is: all said together, as each is from the others. */
const WHERE = ["on", "x", "y"];

/** `mine`, edited here from `base`, with what `theirs`, edited elsewhere from it, changed
 * too. Of one both changed, each has its own part: where it is, say, or what's in it. */
export function mergedThings(base: Things, mine: Things, theirs: Things): Things {
  const by = (list: Things) => new Map(list.map((t) => [t.id, t]));
  const [b, t] = [by(base), by(theirs)];
  return (mergedShapes(base, mine, theirs) as Things).map((m) => {
    const [was, other] = [b.get(m.id), t.get(m.id)];
    if (!was || !other || m === other || was === other || was === m) return m;
    const [x, y, z] = [was, m, other] as unknown as [Fields, Fields, Fields];
    const same = (k: string) => JSON.stringify(x[k]) === JSON.stringify(y[k]);
    const stays = WHERE.every(same);
    const out: Fields = {};
    for (const k of new Set([...Object.keys(y), ...Object.keys(z)])) {
      const v = (WHERE.includes(k) ? stays : same(k)) ? z[k] : y[k];
      if (v !== undefined) out[k] = v;
    }
    if (was.paras && m.paras && other.paras) out.paras = merged(was.paras, m.paras, other.paras);
    return out as unknown as Placed;
  });
}

/** The merge patch that makes `was` be `now`. Null if nothing differs. */
export function placedPatch(was: Things, now: Things): Fields | null {
  const { things: all, order: stack } = patched(was.map(bare), now.map(bare));
  // A box's paragraphs are kept as the document's are, so edits of two both stay.
  const before = new Map(was.map((t) => [t.id, t]));
  const words = boxesIn(now).flatMap((t) => {
    const old = before.get(t.id)?.paras;
    const patch = old === t.paras ? null : old ? patchFor(old, t.paras) : asData(t.paras);
    return patch ? [[t.id, { ...(all?.[t.id] as Fields | undefined), ...patch }] as const] : [];
  });
  const placed = all || words.length > 0 ? { ...all, ...Object.fromEntries(words) } : undefined;
  return placed || stack ? { ...(placed ? { placed } : {}), ...(stack ? { stack } : {}) } : null;
}
