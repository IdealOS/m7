// Draw the tile images: `node tools/draw-tiles.ts` writes assets/<kind>.png for
// each of the 42 kinds of tile (src/tiles.ts). Each is the tile's ivory face
// and, below and to the right, its side: a bone layer on a jade back, as a real
// tile is made. The art is this app's own: dots as rings, bamboo as jointed
// canes, characters as brush-like strokes of the numerals over a red 万, the
// winds as compass letters, and flowers and seasons each with a picture.
//
// The drawing is deterministic, so the PNGs (committed, since the build has no
// step to run this) change only when this file does; test/assets.test.ts checks
// they're up to date. The rasterizer is the Cards app's.

import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { arc, Canvas, circle, ellipse, hex, type Point, polygon, type Rgba, roundRect, segment, type Shape, stroke, union } from "../../cards/tools/raster.ts";
import { FACE_H, FACE_W, SIDE } from "../src/table.ts";
import { DRAGONS, FLOWERS, type Kind, KINDS, SEASONS, SUITS, tileFile, WINDS } from "../src/tiles.ts";

/** The tile's size in the units everything below is drawn in. */
const WIDTH = FACE_W + SIDE;
const HEIGHT = FACE_H + SIDE;
/** Pixels per unit, as for the Cards app's cards: sharp on the big tiles of a big
 * window, and still even on small ones, as the compositor scales an image with one
 * bilinear sample a pixel and no mipmaps. */
const ZOOM = 1.5;
/** The images' size in pixels. */
export const PIXELS = { width: Math.round(WIDTH * ZOOM), height: Math.round(HEIGHT * ZOOM) } as const;

const RADIUS = 14;
const IVORY = hex("#fbf7ec");
const FACE_EDGE = hex("#cbbf9f");
const BONE = hex("#e9dfc6");
const BONE_DARK = hex("#d6c9a8");
const JADE = hex("#2f7d62");
const JADE_DARK = hex("#1f5a46");

const INK = hex("#1d2a44");
const RED = hex("#c0392b");
const GREEN = hex("#2e8b57");
const GREEN_DARK = hex("#1d6640");
const BLUE = hex("#1f5fa8");
const GOLD = hex("#e0a100");
const ORANGE = hex("#e06a1b");
const PINK = hex("#d6457a");
const PURPLE = hex("#8e44ad");

// The picture's area on the face, inside its edge.
const AX = 14;
const AY = 14;
const AW = FACE_W - 28;
const AH = FACE_H - 28;
/** A point in the picture area, from fractions of it. */
const P = (fx: number, fy: number): Point => [AX + fx * AW, AY + fy * AH];

// --- Helpers ------------------------------------------------------------------------

/** `points` turned `deg` degrees (clockwise, as y is down) about (`cx`, `cy`). */
function turn(points: readonly Point[], cx: number, cy: number, deg: number): Point[] {
  const a = (deg * Math.PI) / 180;
  const [c, s] = [Math.cos(a), Math.sin(a)];
  return points.map(([x, y]) => [cx + (x - cx) * c - (y - cy) * s, cy + (x - cx) * s + (y - cy) * c]);
}

/** An ellipse `rx` by `ry` about (`cx`, `cy`), turned `deg` degrees. */
function oval(cx: number, cy: number, rx: number, ry: number, deg: number): Shape {
  return polygon(turn(arc(cx, cy, rx, ry, 0, 360), cx, cy, deg));
}

/** A leaf: pointed at both ends, from `base` reaching `len` at angle `deg` (0 right, 90 down). */
function leaf(base: Point, len: number, width: number, deg: number): Shape {
  const [bx, by] = base;
  const pts: Point[] = [];
  for (let i = 0; i <= 16; i++) {
    const t = i / 16;
    pts.push([bx + t * len, by - Math.sin(t * Math.PI) * width]);
  }
  for (let i = 15; i > 0; i--) {
    const t = i / 16;
    pts.push([bx + t * len, by + Math.sin(t * Math.PI) * width * 0.75]);
  }
  return polygon(turn(pts, bx, by, deg));
}

/** A ring: the band between two circles. */
function ringShape(cx: number, cy: number, r: number, width: number): Shape {
  const outer = circle(cx, cy, r);
  const inner = circle(cx, cy, r - width);
  return { box: outer.box, inside: (x, y) => outer.inside(x, y) && !inner.inside(x, y) };
}

/** Strokes given in a unit box, scaled to `w` by `h` with the top left at (`x`, `y`). */
function strokes(lines: readonly (readonly Point[])[], x: number, y: number, w: number, h: number, width: number): Shape {
  return union(lines.map((l) => stroke(l.map(([px, py]): Point => [x + px * w, y + py * h]), width)));
}

// --- The tile ---------------------------------------------------------------------------

/** A blank tile: the jade back and bone layer showing below and to the right, and the face. */
function blank(): Canvas {
  const c = new Canvas(WIDTH, HEIGHT, ZOOM);
  for (let t = SIDE; t >= 1; t--) {
    const back = t > SIDE * 0.45;
    const deep = t === SIDE || t === Math.ceil(SIDE * 0.45) + 1;
    c.fill(roundRect(t, t, FACE_W, FACE_H, RADIUS), back ? (deep ? JADE_DARK : JADE) : t === 1 ? BONE_DARK : BONE);
  }
  c.fill(roundRect(0, 0, FACE_W, FACE_H, RADIUS), FACE_EDGE);
  c.fill(roundRect(1.5, 1.5, FACE_W - 3, FACE_H - 3, RADIUS - 1.5), IVORY);
  return c;
}

// --- Dots -------------------------------------------------------------------------------

function dot(c: Canvas, [cx, cy]: Point, r: number, colour: Rgba): void {
  c.fill(circle(cx, cy, r), colour);
  c.fill(circle(cx, cy, r * 0.8), IVORY);
  c.fill(circle(cx, cy, r * 0.62), colour);
  c.fill(circle(cx, cy, r * 0.3), IVORY);
  c.fill(circle(cx, cy, r * 0.14), colour);
}

const DOTS: Record<number, { at: Point[]; r: number; colours: Rgba[] }> = {
  2: { at: [[0.5, 0.25], [0.5, 0.75]], r: 27, colours: [BLUE, GREEN] },
  3: { at: [[0.2, 0.17], [0.5, 0.5], [0.8, 0.83]], r: 21, colours: [BLUE, RED, GREEN] },
  4: { at: [[0.27, 0.25], [0.73, 0.25], [0.27, 0.75], [0.73, 0.75]], r: 22, colours: [BLUE, GREEN, GREEN, BLUE] },
  5: { at: [[0.22, 0.2], [0.78, 0.2], [0.5, 0.5], [0.22, 0.8], [0.78, 0.8]], r: 20, colours: [BLUE, GREEN, RED, GREEN, BLUE] },
  6: { at: [[0.27, 0.16], [0.73, 0.16], [0.27, 0.5], [0.73, 0.5], [0.27, 0.84], [0.73, 0.84]], r: 19, colours: [GREEN, GREEN, RED, RED, RED, RED] },
  7: {
    at: [[0.2, 0.1], [0.5, 0.21], [0.8, 0.32], [0.28, 0.6], [0.72, 0.6], [0.28, 0.88], [0.72, 0.88]],
    r: 15.5,
    colours: [GREEN, GREEN, GREEN, RED, RED, RED, RED],
  },
  8: {
    at: [0.11, 0.37, 0.63, 0.89].flatMap((y): Point[] => [[0.28, y], [0.72, y]]),
    r: 16,
    colours: Array<Rgba>(8).fill(BLUE),
  },
  9: {
    at: [0.16, 0.5, 0.84].flatMap((y): Point[] => [[0.18, y], [0.5, y], [0.82, y]]),
    r: 17,
    colours: [BLUE, BLUE, BLUE, RED, RED, RED, GREEN, GREEN, GREEN],
  },
};

function dots(c: Canvas, n: number): void {
  if (n === 1) {
    // One big medallion: a ring of petals round a ringed centre.
    const [cx, cy] = P(0.5, 0.5);
    c.fill(circle(cx, cy, 50), GREEN);
    c.fill(circle(cx, cy, 46), IVORY);
    for (let k = 0; k < 12; k++) {
      const [px, py] = turn([[cx, cy - 37]], cx, cy, k * 30)[0];
      c.fill(circle(px, py, 7), k % 2 ? RED : BLUE);
    }
    dot(c, [cx, cy], 27, RED);
    return;
  }
  const d = DOTS[n];
  d.at.forEach(([fx, fy], i) => dot(c, P(fx, fy), d.r, d.colours[i]));
}

// --- Bamboo ---------------------------------------------------------------------------

/** A cane centred on `at`, `len` tall: a jointed stick with a joint in the middle. */
function cane(c: Canvas, [cx, cy]: Point, len: number, colour: Rgba, dark: Rgba): void {
  const w = 16;
  const top = cy - len / 2;
  c.fill(roundRect(cx - w / 2, top, w, len, 6), dark);
  c.fill(roundRect(cx - w / 2 + 2, top + 2, w - 4, len - 4, 4), colour);
  for (const y of [top + 4, cy, top + len - 4]) c.fill(roundRect(cx - w / 2 - 1.5, y - 2.5, w + 3, 5, 2.5), dark);
  // A highlight down the left of each section.
  c.fill(segment([cx - 3.5, top + 9], [cx - 3.5, cy - 6], 2.6), [255, 255, 255, 110]);
  c.fill(segment([cx - 3.5, cy + 6], [cx - 3.5, top + len - 9], 2.6), [255, 255, 255, 110]);
}

const BAMBOO: Record<number, { at: Point[]; len: number; red?: number[]; blue?: number[] }> = {
  2: { at: [[0.5, 0.26], [0.5, 0.74]], len: 64, blue: [0] },
  3: { at: [[0.5, 0.26], [0.3, 0.74], [0.7, 0.74]], len: 62, blue: [0] },
  4: { at: [[0.3, 0.26], [0.7, 0.26], [0.3, 0.74], [0.7, 0.74]], len: 62, blue: [1, 2] },
  5: { at: [[0.22, 0.26], [0.78, 0.26], [0.5, 0.5], [0.22, 0.74], [0.78, 0.74]], len: 60, red: [2], blue: [1, 3] },
  6: { at: [[0.2, 0.26], [0.5, 0.26], [0.8, 0.26], [0.2, 0.74], [0.5, 0.74], [0.8, 0.74]], len: 62, blue: [3, 4, 5] },
  7: { at: [[0.5, 0.15], [0.2, 0.5], [0.5, 0.5], [0.8, 0.5], [0.2, 0.84], [0.5, 0.84], [0.8, 0.84]], len: 44, red: [0] },
  8: { at: [0.13, 0.38, 0.62, 0.87].flatMap((x): Point[] => [[x, 0.26], [x, 0.74]]), len: 62, red: [2, 5] },
  9: { at: [0.17, 0.5, 0.83].flatMap((y): Point[] => [[0.2, y], [0.5, y], [0.8, y]]), len: 44, red: [1, 4, 7], blue: [0, 3, 6] },
};

function bamboo(c: Canvas, n: number): void {
  if (n === 1) {
    // One tall cane in leaf, with a red sun behind it.
    const [cx, cy] = P(0.5, 0.5);
    c.fill(circle(cx + 22, cy - 46, 20), RED);
    cane(c, [cx, cy], 140, GREEN, GREEN_DARK);
    for (const [y, deg, len] of [[cy - 30, -30, 42], [cy - 8, 200, 40], [cy + 22, -20, 44], [cy + 40, 210, 36]] as const) {
      c.fill(leaf([cx + (deg > 90 ? -5 : 5), y], len, 9, deg), GREEN_DARK);
    }
    return;
  }
  const b = BAMBOO[n];
  b.at.forEach(([fx, fy], i) => {
    const colour = b.red?.includes(i) ? RED : b.blue?.includes(i) ? BLUE : GREEN;
    const dark = b.red?.includes(i) ? hex("#8e2a20") : b.blue?.includes(i) ? hex("#164578") : GREEN_DARK;
    cane(c, P(fx, fy), b.len, colour, dark);
  });
}

// --- Characters --------------------------------------------------------------------

/** The numerals one to nine, as strokes in a unit box. */
const NUMERALS: Record<number, Point[][]> = {
  1: [[[0.02, 0.52], [0.98, 0.48]]],
  2: [[[0.2, 0.28], [0.8, 0.26]], [[0.02, 0.78], [0.98, 0.76]]],
  3: [[[0.18, 0.12], [0.82, 0.1]], [[0.26, 0.48], [0.74, 0.47]], [[0.02, 0.88], [0.98, 0.86]]],
  4: [
    [[0.08, 0.1], [0.08, 0.95]],
    [[0.08, 0.1], [0.92, 0.1], [0.92, 0.95]],
    [[0.08, 0.88], [0.92, 0.88]],
    [[0.38, 0.12], [0.36, 0.45], [0.22, 0.68]],
    [[0.6, 0.12], [0.6, 0.58], [0.76, 0.62]],
  ],
  5: [[[0.14, 0.08], [0.86, 0.06]], [[0.45, 0.08], [0.32, 0.88]], [[0.18, 0.46], [0.74, 0.45], [0.7, 0.88]], [[0.02, 0.9], [0.98, 0.88]]],
  6: [[[0.46, 0.0], [0.54, 0.14]], [[0.04, 0.34], [0.96, 0.32]], [[0.36, 0.52], [0.14, 0.92]], [[0.64, 0.52], [0.88, 0.9]]],
  7: [[[0.02, 0.46], [0.98, 0.3]], [[0.38, 0.04], [0.38, 0.76], [0.48, 0.9], [0.94, 0.9], [0.96, 0.72]]],
  8: [[[0.38, 0.12], [0.33, 0.56], [0.06, 0.92]], [[0.6, 0.16], [0.68, 0.58], [0.96, 0.9]]],
  9: [[[0.38, 0.02], [0.38, 0.42], [0.26, 0.74], [0.04, 0.94]], [[0.08, 0.32], [0.7, 0.32], [0.68, 0.86], [0.78, 0.95], [0.95, 0.95], [0.97, 0.78]]],
};

/** 万, ten thousand, which the character suit counts in. */
const WAN: Point[][] = [[[0.04, 0.1], [0.96, 0.08]], [[0.42, 0.1], [0.36, 0.54], [0.08, 0.96]], [[0.38, 0.44], [0.84, 0.44], [0.8, 0.86], [0.68, 0.96], [0.56, 0.9]]];

function characters(c: Canvas, n: number): void {
  c.fill(strokes(NUMERALS[n], AX + 14, AY + 6, AW - 28, 64, 10), INK);
  c.fill(strokes(WAN, AX + 18, AY + 88, AW - 36, 70, 11), RED);
}

// --- Winds and dragons ---------------------------------------------------------------

const LETTERS: Record<(typeof WINDS)[number], Point[][]> = {
  east: [[[0.8, 0], [0.05, 0], [0.05, 1], [0.8, 1]], [[0.05, 0.5], [0.66, 0.5]]],
  south: [[...arc(0.45, 0.25, 0.38, 0.25, 335, 90), ...arc(0.45, 0.75, 0.4, 0.25, 270, 515)]],
  west: [[[0, 0], [0.22, 1], [0.5, 0.32], [0.78, 1], [1, 0]]],
  north: [[[0.08, 1], [0.08, 0], [0.84, 1], [0.84, 0]]],
};

function wind(c: Canvas, w: (typeof WINDS)[number]): void {
  const [cx, cy] = P(0.5, 0.52);
  c.fill(ringShape(cx, cy, 52, 3), hex("#c9d4e6"));
  // A small red pointer on the ring, the way the wind is: north up.
  const deg = { north: 0, east: 90, south: 180, west: 270 }[w];
  c.fill(polygon(turn([[cx, cy - 64], [cx - 9, cy - 48], [cx + 9, cy - 48]], cx, cy, deg)), RED);
  const lw = w === "west" ? 60 : 54;
  c.fill(strokes(LETTERS[w], cx - lw / 2, cy - 34, lw, 68, 12), INK);
}

function dragon(c: Canvas, d: (typeof DRAGONS)[number]): void {
  const [cx, cy] = P(0.5, 0.5);
  if (d === "red") {
    // 中, the middle: a box with a stroke through it.
    const lines: Point[][] = [[[0.08, 0.26], [0.08, 0.72]], [[0.08, 0.26], [0.92, 0.26], [0.92, 0.72]], [[0.08, 0.7], [0.92, 0.7]], [[0.5, 0], [0.5, 1]]];
    c.fill(strokes(lines, cx - 46, cy - 66, 92, 132, 14), RED);
  } else if (d === "green") {
    // A sprig of three leaves on a stem, in a green ring.
    c.fill(ringShape(cx, cy, 54, 6), GREEN);
    c.fill(segment([cx, cy + 40], [cx, cy - 4], 6), GREEN_DARK);
    c.fill(leaf([cx, cy - 2], 46, 13, -90), GREEN);
    c.fill(leaf([cx - 2, cy + 6], 40, 11, 215), GREEN);
    c.fill(leaf([cx + 2, cy + 6], 40, 11, -35), GREEN);
    c.fill(segment([cx, cy - 6], [cx, cy - 38], 2), GREEN_DARK);
  } else {
    // A blank blue frame, as plain as its name.
    const frame = (inset: number, width: number) => {
      const o = roundRect(AX + inset, AY + inset, AW - 2 * inset, AH - 2 * inset, 8);
      const i = roundRect(AX + inset + width, AY + inset + width, AW - 2 * (inset + width), AH - 2 * (inset + width), 6);
      return { box: o.box, inside: (x: number, y: number) => o.inside(x, y) && !i.inside(x, y) };
    };
    c.fill(frame(6, 7), BLUE);
    c.fill(frame(18, 3), BLUE);
  }
}

// --- Flowers and seasons --------------------------------------------------------------

const DIGITS: Record<number, Point[][]> = {
  1: [[[0.1, 0.22], [0.45, 0], [0.45, 1]]],
  2: [[...arc(0.4, 0.28, 0.32, 0.28, 200, 380), [0.05, 1], [0.8, 1]]],
  3: [[...arc(0.4, 0.26, 0.3, 0.25, 210, 450), ...arc(0.4, 0.74, 0.33, 0.26, 270, 510)]],
  4: [[[0.6, 1], [0.6, 0], [0.02, 0.7], [0.85, 0.7]]],
};

/** The tile's number, small at the top left, in `colour`. */
function corner(c: Canvas, n: number, colour: Rgba): void {
  c.fill(strokes(DIGITS[n], AX + 2, AY + 2, 18, 26, 4.5), colour);
}

function flower(c: Canvas, n: number): void {
  const [cx, cy] = P(0.54, 0.42);
  // A stem and two leaves under every flower.
  c.fill(stroke([[cx, cy + 20], [cx - 4, cy + 60], [cx - 12, cy + 88]], 5), GREEN_DARK);
  c.fill(leaf([cx - 4, cy + 58], 34, 9, 200), GREEN);
  c.fill(leaf([cx - 3, cy + 50], 32, 8, -25), GREEN);
  const petals = (count: number, dist: number, rx: number, ry: number, colour: Rgba, offset = 0) => {
    for (let k = 0; k < count; k++) {
      const deg = offset + (k * 360) / count;
      const [px, py] = turn([[cx, cy - dist]], cx, cy, deg)[0];
      c.fill(oval(px, py, rx, ry, deg), colour);
    }
  };
  if (n === 1) {
    // Plum: five round petals.
    petals(5, 19, 15, 15, PINK);
    c.fill(circle(cx, cy, 9), GOLD);
  } else if (n === 2) {
    // Orchid: three long petals and three short.
    petals(3, 22, 9, 22, PURPLE, 60);
    petals(3, 16, 9, 14, hex("#b57edc"));
    c.fill(circle(cx, cy, 7), GOLD);
  } else if (n === 3) {
    // Chrysanthemum: many thin petals, two rows.
    petals(16, 24, 4.5, 14, GOLD);
    petals(12, 14, 4, 10, ORANGE, 15);
    c.fill(circle(cx, cy, 7), ORANGE);
  } else {
    // Peony: big petals behind small.
    petals(6, 20, 16, 14, RED);
    petals(6, 11, 10, 9, hex("#e8707f"), 30);
    c.fill(circle(cx, cy, 6), GOLD);
  }
  corner(c, n, RED);
}

function season(c: Canvas, n: number): void {
  const [cx, cy] = P(0.54, 0.5);
  if (n === 1) {
    // Spring: a sprout, two leaves opening on a stem from the ground.
    c.fill(roundRect(cx - 40, cy + 50, 80, 10, 5), hex("#8a6a3d"));
    c.fill(stroke([[cx, cy + 52], [cx + 2, cy + 10], [cx - 2, cy - 30]], 6), GREEN_DARK);
    c.fill(leaf([cx, cy - 8], 44, 15, -40), GREEN);
    c.fill(leaf([cx - 1, cy + 12], 42, 14, 215), GREEN);
    c.fill(leaf([cx - 2, cy - 28], 26, 8, -100), hex("#6cbf7a"));
  } else if (n === 2) {
    // Summer: the sun.
    for (let k = 0; k < 12; k++) {
      const [a, b] = turn([[cx, cy - 32], [cx, cy - 52]], cx, cy, k * 30);
      c.fill(segment(a, b, 7), ORANGE);
    }
    c.fill(circle(cx, cy, 26), GOLD);
    c.fill(circle(cx - 7, cy - 7, 8), hex("#f6d36b"));
  } else if (n === 3) {
    // Autumn: a falling leaf, its veins showing.
    const pts: Point[] = [
      [0, -1], [0.22, -0.55], [0.62, -0.72], [0.48, -0.25], [0.95, -0.05], [0.45, 0.2], [0.55, 0.62], [0.08, 0.45], [0, 0.8],
      [-0.08, 0.45], [-0.55, 0.62], [-0.45, 0.2], [-0.95, -0.05], [-0.48, -0.25], [-0.62, -0.72], [-0.22, -0.55],
    ];
    const shape = turn(pts.map(([x, y]): Point => [cx + x * 52, cy + y * 52]), cx, cy, 20);
    c.fill(polygon(shape), ORANGE);
    const vein = (to: Point) => c.fill(segment(turn([[cx, cy + 40]], cx, cy, 20)[0], turn([to], cx, cy, 20)[0], 2.5), RED);
    vein([cx, cy - 46]);
    vein([cx + 40, cy - 4]);
    vein([cx - 40, cy - 4]);
    c.fill(segment(turn([[cx, cy + 40]], cx, cy, 20)[0], turn([[cx, cy + 62]], cx, cy, 20)[0], 4), hex("#8a4a1d"));
  } else {
    // Winter: a snowflake, six arms with branches.
    const arms: Shape[] = [];
    for (let k = 0; k < 6; k++) {
      const arm: Point[][] = [
        [[cx, cy], [cx, cy - 54]],
        [[cx, cy - 26], [cx - 13, cy - 39]],
        [[cx, cy - 26], [cx + 13, cy - 39]],
        [[cx, cy - 42], [cx - 9, cy - 51]],
        [[cx, cy - 42], [cx + 9, cy - 51]],
      ];
      for (const line of arm) arms.push(stroke(turn(line, cx, cy, k * 60), 5));
    }
    c.fill(union(arms), BLUE);
    c.fill(circle(cx, cy, 7), IVORY);
    c.fill(ringShape(cx, cy, 9, 3), BLUE);
  }
  corner(c, n, BLUE);
}

// --- All of them ---------------------------------------------------------------------

/** The tile showing `kind`, as a PNG. */
export function tile(kind: Kind): Uint8Array {
  const c = blank();
  const suit = SUITS.find((s) => kind.startsWith(s));
  const n = Number(kind.slice(-1));
  if (suit === "dots") dots(c, n);
  else if (suit === "bamboo") bamboo(c, n);
  else if (suit === "chars") characters(c, n);
  else if ((WINDS as readonly string[]).includes(kind)) wind(c, kind as (typeof WINDS)[number]);
  else if ((DRAGONS as readonly string[]).includes(kind)) dragon(c, kind as (typeof DRAGONS)[number]);
  else if ((FLOWERS as readonly string[]).includes(kind)) flower(c, n);
  else if ((SEASONS as readonly string[]).includes(kind)) season(c, n);
  else throw new Error(`no drawing for ${kind}`);
  return c.png();
}

/** Every image: its file name and bytes. */
export function all(): [string, Uint8Array][] {
  return KINDS.map((k) => [tileFile(k), tile(k)]);
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const dir = join(dirname(fileURLToPath(import.meta.url)), "..", "assets");
  mkdirSync(dir, { recursive: true });
  let bytes = 0;
  const drawn = all();
  for (const [name, png] of drawn) {
    writeFileSync(join(dir, name), png);
    bytes += png.length;
  }
  console.log(`wrote ${drawn.length} images, ${Math.round(bytes / 1024)} KB, to ${dir}`);
}
