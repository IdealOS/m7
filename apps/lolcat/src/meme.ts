// A lolcat: a picture, how it's cropped, and its captions; and where all of that goes
// on the page it's drawn on, which has a unit for each pixel of the finished JPEG.

import type { CanvasView } from "moxonkit";

export interface Picture {
  blob: string;
  /** Its size, the right way up. */
  w: number;
  h: number;
  /** Quarter turns clockwise it's drawn turned by, as Photos has it. */
  turn: number;
}

export interface Meme {
  picture: Picture | null;
  top: string;
  bottom: string;
  /** 1 shows the whole picture, up to `MOST_ZOOM`. */
  zoom: number;
  /** Which part shows, zoomed in: 0 the left (or top) edge, 1 the right (or bottom). */
  x: number;
  y: number;
  /** The captions' size and their outline's, 1 as usual. */
  size: number;
  outline: number;
}

export const MOST_ZOOM = 3;
/** How far the size and outline sliders go, either way of 1. */
export const LEAST = 0.6;
export const MOST = 1.6;
/** The longest side of a finished picture, px. */
export const MOST_PX = 2048;

export const FIRST: Meme = { picture: null, top: "I can haz", bottom: "cheezburger?", zoom: 1, x: 0.5, y: 0.5, size: 1, outline: 1 };

const clamp = (v: number, least: number, most: number) => Math.min(most, Math.max(least, v));

/** `m` with picture `p`, all of it showing. The captions stay. */
export const withPicture = (m: Meme, p: Picture): Meme => ({ ...m, picture: p, zoom: 1, x: 0.5, y: 0.5 });

/** The finished picture's size: the picture's own, unless that's too large. */
export function pageOf(p: Picture): { w: number; h: number } {
  const k = Math.min(1, MOST_PX / Math.max(p.w, p.h));
  return { w: Math.max(1, Math.round(p.w * k)), h: Math.max(1, Math.round(p.h * k)) };
}

/** Where the picture goes on a page `w` by `h`, which cuts off what's outside. */
export function placed(m: Meme, w: number, h: number): { x: number; y: number; w: number; h: number } {
  const spare = m.zoom - 1;
  return { x: 0 - w * spare * m.x, y: 0 - h * spare * m.y, w: w * m.zoom, h: h * m.zoom };
}

// --- Panning ----------------------------------------------------------------------
//
// An empty canvas over the picture does the dragging, scrolling and pinching. What it
// shows is an area as large as itself, which it can't go past the edges of.

/** Where the canvas over a picture shown `w` by `h` looks. */
export function viewOf(m: Meme, w: number, h: number): CanvasView {
  const spare = 1 - 1 / m.zoom;
  return { x: w * spare * m.x, y: h * spare * m.y, zoom: m.zoom };
}

/** `m` with the part showing that `v` looks at. */
export function lookedAt(m: Meme, v: CanvasView, w: number, h: number): Meme {
  const zoom = clamp(v.zoom, 1, MOST_ZOOM);
  const spare = 1 - 1 / zoom;
  // With the whole picture showing there's no part to choose: the middle, to zoom into.
  if (spare < 1e-3) return { ...m, zoom: 1, x: 0.5, y: 0.5 };
  return { ...m, zoom, x: clamp(v.x / (w * spare), 0, 1), y: clamp(v.y / (h * spare), 0, 1) };
}

/** `m` with the part showing `dx` and `dy` of the page further on. */
export function nudged(m: Meme, dx: number, dy: number): Meme {
  const spare = m.zoom - 1;
  if (spare < 1e-3) return m;
  return { ...m, x: clamp(m.x + dx / spare, 0, 1), y: clamp(m.y + dy / spare, 0, 1) };
}

// --- Captions ---------------------------------------------------------------------

/** Captions are in Inter at its heaviest, squeezed to about as narrow as Impact. */
export const SQUEEZE = 0.72;
/** How far under a label's top its letters stand, in its font size. */
const ASCENT = 1.014;
/** How tall capitals are, and how far apart lines stand, in the font size. */
const CAPITAL = 0.727;
const LEADING = 0.95;

/** How wide Inter's characters are at weight 900, in thousandths of the font size. */
const WIDTHS: Record<string, number> = {
  " ": 199, "!": 381, '"': 625, "#": 662, $: 666, "%": 1044, "&": 695, "'": 372, "(": 388, ")": 388, "*": 697, "+": 693, ",": 373, "-": 475, ".": 373, "/": 412,
  0: 711, 1: 452, 2: 646, 3: 669, 4: 702, 5: 646, 6: 675, 7: 595, 8: 679, 9: 675, ":": 373, ";": 378, "<": 693, "=": 693, ">": 693, "?": 601, "@": 1059,
  A: 795, B: 668, C: 748, D: 723, E: 613, F: 584, G: 754, H: 750, I: 291, J: 596, K: 759, L: 565, M: 956, N: 770, O: 775, P: 656, Q: 787, R: 668, S: 666,
  T: 687, U: 722, V: 795, W: 1082, X: 786, Y: 775, Z: 694, "’": 353, "‘": 353, "“": 625, "”": 610, "…": 1119, "–": 500, "—": 1000,
};

/** How wide `line` is, squeezed, at font size 1. */
export function widthOf(line: string): number {
  let sum = 0;
  // An accent adds nothing to its letter's width; what isn't in the table is wide.
  for (const c of line.normalize("NFD")) if (!/\p{M}/u.test(c)) sum += WIDTHS[c] ?? 1000;
  return (sum / 1000) * SQUEEZE;
}

/** A caption's lines in capitals: broken where it's typed so, and where one would be
 * wider than `width` at font size 1. A word that's wider still has a line to itself. */
export function wrapped(text: string, width: number): string[] {
  return text
    .toUpperCase()
    .split("\n")
    .flatMap((typed) => {
      const lines: string[] = [];
      for (const word of typed.split(/\s+/).filter(Boolean)) {
        const last = lines.at(-1);
        if (last !== undefined && widthOf(`${last} ${word}`) <= width) lines[lines.length - 1] = `${last} ${word}`;
        else lines.push(word);
      }
      return lines;
    });
}

export interface Line {
  key: string;
  text: string;
  /** The top of its label, on the page. */
  y: number;
}

export interface Captions {
  /** The font size, and the outline's width past the letters. */
  size: number;
  outline: number;
  lines: Line[];
}

/** The captions on a page `w` by `h`. */
export function captionsOf(m: Meme, w: number, h: number): Captions {
  const wanted = w * 0.11 * m.size;
  const room = w * 0.88;
  // A word too long for a line makes them all smaller, so that none is cut off.
  const words = `${m.top} ${m.bottom}`.toUpperCase().split(/\s+/);
  const size = Math.min(wanted, room / Math.max(0.1, ...words.map(widthOf)));
  const edge = h * 0.04;
  const at = (baseline: number) => baseline - ASCENT * size;
  const top = wrapped(m.top, room / size).map((text, i) => ({ key: `top ${i}`, text, y: at(edge + (CAPITAL + i * LEADING) * size) }));
  const low = wrapped(m.bottom, room / size);
  const bottom = low.map((text, i) => ({ key: `bottom ${i}`, text, y: at(h - edge - (low.length - 1 - i) * LEADING * size) }));
  return { size, outline: size * 0.06 * m.outline, lines: [...top, ...bottom] };
}

/** What a saved one is called in Photos. */
export const titleOf = (m: Meme): string => [m.top, m.bottom].map((t) => t.trim().replace(/\s+/g, " ")).filter(Boolean).join(" ") || "Lolcat";

// --- Documents ----------------------------------------------------------------------

export const LOLCAT = "Lolcat";

const blobOf = (v: unknown): string | undefined => {
  const hash = typeof v === "object" && v !== null ? (v as { $blob?: unknown }).$blob : undefined;
  return typeof hash === "string" ? hash : undefined;
};
const positive = (v: unknown): number | undefined => (typeof v === "number" && v > 0 ? v : undefined);

/** The lolcat in a document's data, as `saved` wrote it. */
export function restored(data: Record<string, unknown>): Meme {
  const number = (v: unknown, least: number, most: number, usual: number) => (typeof v === "number" ? clamp(v, least, most) : usual);
  const text = (v: unknown, usual: string) => (typeof v === "string" ? v : usual);
  const p = (typeof data.picture === "object" && data.picture !== null ? data.picture : {}) as Record<string, unknown>;
  const [blob, w, h] = [blobOf(p.blob), positive(p.w), positive(p.h)];
  return {
    picture: blob && w && h ? { blob, w, h, turn: number(p.turn, 0, 3, 0) } : null,
    top: text(data.top, FIRST.top),
    bottom: text(data.bottom, FIRST.bottom),
    zoom: number(data.zoom, 1, MOST_ZOOM, 1),
    x: number(data.x, 0, 1, 0.5),
    y: number(data.y, 0, 1, 0.5),
    size: number(data.size, LEAST, MOST, 1),
    outline: number(data.outline, LEAST, MOST, 1),
  };
}

/** `m` as a document's data. Naming the picture's blob keeps db from deleting it. */
export function saved(m: Meme): Record<string, unknown> {
  const { picture: p, ...rest } = m;
  return { ...rest, picture: p && { blob: { $blob: p.blob }, w: p.w, h: p.h, turn: p.turn } };
}

/** The picture in an `Image` document, as Photos shows it, if there is one. */
export function pictureOf(data: Record<string, unknown>): Picture | null {
  // A WebP or GIF has a copy that can be drawn, already upright.
  const display = blobOf(data.display);
  const blob = display ?? blobOf(data.blob);
  const [w, h] = [positive(data.width), positive(data.height)];
  if (!blob || !w || !h) return null;
  const turn = typeof data.turn === "number" ? ((data.turn % 4) + 4) % 4 : 0;
  // Its size is as its pixels are stored: on their side, for some cameras' photos.
  const sideways = (Number(data.orientation ?? 1) >= 5) !== (turn % 2 === 1);
  return sideways ? { blob, w: h, h: w, turn } : { blob, w, h, turn };
}
