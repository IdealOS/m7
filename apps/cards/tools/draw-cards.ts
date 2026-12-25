// Draw the card images: `node tools/draw-cards.ts` writes assets/AS.png ...
// assets/KC.png (a face for each card) and assets/back.png, the one back every
// face-down card shows. The faces are an original design: corner indices, pips
// laid out the usual way, and framed court cards with a crown each.
//
// The drawing is deterministic, so the PNGs (committed, since the build has no
// step to run this) change only when this file does; test/assets.test.ts checks
// they're up to date.

import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import {
  arc,
  Canvas,
  circle,
  clip,
  ellipse,
  hex,
  type Point,
  polygon,
  type Rgba,
  roundRect,
  segment,
  type Shape,
  stroke,
  turned,
  union,
} from "./raster.ts";

/** The card's size in the units everything below is drawn in. */
const WIDTH = 200;
const HEIGHT = 280;
/** Pixels per unit. The compositor scales an image with one bilinear sample a
 * pixel and no mipmaps, so this is a compromise: 300 pixels across is sharp on
 * the big cards of a big window (187 logical pixels in one 1800 by 1000), and
 * still even on the smallest at the window's first size (Spider's 93). At 400 the
 * back's lattice breaks up there, and all 53 images take 45 MB of texture rather
 * than 25. */
const ZOOM = 1.5;
/** The images' size in pixels. */
export const PIXELS = { width: WIDTH * ZOOM, height: HEIGHT * ZOOM } as const;

export const SUITS = ["S", "H", "D", "C"] as const;
export const RANKS = ["A", "2", "3", "4", "5", "6", "7", "8", "9", "10", "J", "Q", "K"] as const;
type Suit = (typeof SUITS)[number];
type Rank = (typeof RANKS)[number];

const RED = hex("#c0283a");
const BLACK = hex("#1d2430");
const EDGE = hex("#aab2bf");
const PAPER = hex("#fdfcf8");
const GOLD = hex("#d1a12a");
const RADIUS = 12;

const ink = (suit: Suit): Rgba => (suit === "H" || suit === "D" ? RED : BLACK);

// --- Suits, centred on (cx, cy), `size` across ---------------------------------

function suitShape(suit: Suit, cx: number, cy: number, size: number): Shape {
  const s = size;
  const p = (x: number, y: number): Point => [cx + x * s, cy + y * s];
  const stem = polygon([p(-0.04, 0.08), p(0.04, 0.08), p(0.17, 0.5), p(-0.17, 0.5)]);
  switch (suit) {
    case "H":
      return union([
        circle(cx - 0.24 * s, cy - 0.17 * s, 0.26 * s),
        circle(cx + 0.24 * s, cy - 0.17 * s, 0.26 * s),
        polygon([p(-0.495, -0.1), p(0.495, -0.1), p(0, 0.47)]),
      ]);
    case "D":
      return polygon([p(0, -0.52), p(0.4, 0), p(0, 0.52), p(-0.4, 0)]);
    case "S":
      return union([
        // A heart upside down, a little smaller, on a stem.
        circle(cx - 0.22 * s, cy + 0.1 * s, 0.235 * s),
        circle(cx + 0.22 * s, cy + 0.1 * s, 0.235 * s),
        polygon([p(-0.45, 0.04), p(0.45, 0.04), p(0, -0.52)]),
        stem,
      ]);
    case "C":
      return union([
        circle(cx, cy - 0.25 * s, 0.22 * s),
        circle(cx - 0.25 * s, cy + 0.07 * s, 0.22 * s),
        circle(cx + 0.25 * s, cy + 0.07 * s, 0.22 * s),
        circle(cx, cy - 0.02 * s, 0.13 * s),
        stem,
      ]);
  }
}

// --- Rank glyphs: strokes in a box `h` tall, from (x, y) at the top left -----------

/** A glyph's strokes in units where the box is 1 tall; most are 0.6 wide. */
function glyphStrokes(rank: Rank): { lines: Point[][]; dots?: [number, number, number, number][]; width: number } {
  switch (rank) {
    case "A":
      return { lines: [[[0, 1], [0.3, 0], [0.6, 1]], [[0.13, 0.64], [0.47, 0.64]]], width: 0.6 };
    case "2":
      return { lines: [[...arc(0.3, 0.27, 0.27, 0.27, 195, 360), ...arc(0.3, 0.27, 0.27, 0.27, 0, 40), [0, 1], [0.6, 1]]], width: 0.6 };
    case "3":
      return { lines: [[...arc(0.3, 0.25, 0.25, 0.25, 205, 450), ...arc(0.3, 0.74, 0.27, 0.26, 270, 515)]], width: 0.6 };
    case "4":
      return { lines: [[[0.46, 1], [0.46, 0], [0, 0.7], [0.62, 0.7]]], width: 0.62 };
    case "5":
      return { lines: [[[0.56, 0], [0.1, 0], [0.06, 0.45], ...arc(0.3, 0.68, 0.29, 0.31, 220, 495)]], width: 0.6 };
    case "6":
      return { lines: [[[0.5, 0.03], ...arc(0.62, 0.62, 0.6, 0.6, 235, 180).slice(1)], arc(0.31, 0.7, 0.28, 0.29, 0, 360)], width: 0.6 };
    case "7":
      return { lines: [[[0, 0], [0.6, 0], [0.2, 1]]], width: 0.6 };
    case "8":
      return { lines: [arc(0.3, 0.25, 0.23, 0.24, 0, 360), arc(0.3, 0.73, 0.28, 0.27, 0, 360)], width: 0.6 };
    case "9":
      return {
        lines: [[[0.1, 0.97], ...arc(-0.02, 0.38, 0.6, 0.6, 55, 0).slice(1)], arc(0.29, 0.3, 0.28, 0.29, 0, 360)],
        width: 0.6,
      };
    case "10":
      return { lines: [[[0.04, 0.16], [0.2, 0], [0.2, 1]], arc(0.66, 0.5, 0.25, 0.5, 0, 360)], width: 0.92 };
    case "J":
      return { lines: [[[0.22, 0], [0.56, 0]], [[0.46, 0], [0.46, 0.72], ...arc(0.25, 0.72, 0.21, 0.27, 0, 160)]], width: 0.6 };
    case "Q":
      return { lines: [arc(0.31, 0.5, 0.3, 0.5, 0, 360), [[0.36, 0.7], [0.64, 1.04]]], width: 0.64 };
    case "K":
      return { lines: [[[0.04, 0], [0.04, 1]], [[0.58, 0], [0.04, 0.6]], [[0.22, 0.4], [0.6, 1]]], width: 0.6 };
  }
}

/** Rank `rank`'s glyph `h` tall, centred on `cx` with its top at `y`, strokes
 * `weight` of `h` thick. */
function glyph(rank: Rank, cx: number, y: number, h: number, weight = 0.15): Shape {
  const g = glyphStrokes(rank);
  const x = cx - (g.width * h) / 2;
  const at = (pts: Point[]): Point[] => pts.map(([px, py]) => [x + px * h, y + py * h]);
  return union(g.lines.map((l) => stroke(at(l), weight * h)));
}

// --- Cards ----------------------------------------------------------------------

/** Where the pips go, in fractions of the pip area: [x, y], lower ones turned. */
function pips(rank: Rank): Point[] {
  const L = 0;
  const M = 0.5;
  const R = 1;
  const corners: Point[] = [[L, 0], [R, 0], [L, 1], [R, 1]];
  switch (rank) {
    case "2":
      return [[M, 0], [M, 1]];
    case "3":
      return [[M, 0], [M, 0.5], [M, 1]];
    case "4":
      return corners;
    case "5":
      return [...corners, [M, 0.5]];
    case "6":
      return [...corners, [L, 0.5], [R, 0.5]];
    case "7":
      return [...corners, [L, 0.5], [R, 0.5], [M, 0.25]];
    case "8":
      return [...corners, [L, 0.5], [R, 0.5], [M, 0.25], [M, 0.75]];
    case "9":
      return [...corners, [L, 1 / 3], [R, 1 / 3], [L, 2 / 3], [R, 2 / 3], [M, 0.5]];
    case "10":
      return [...corners, [L, 1 / 3], [R, 1 / 3], [L, 2 / 3], [R, 2 / 3], [M, 1 / 6], [M, 5 / 6]];
    default:
      return [];
  }
}

function blank(): Canvas {
  const c = new Canvas(WIDTH, HEIGHT, ZOOM);
  c.fill(roundRect(0, 0, WIDTH, HEIGHT, RADIUS), EDGE);
  c.fill(roundRect(2, 2, WIDTH - 4, HEIGHT - 4, RADIUS - 2), PAPER);
  return c;
}

/** The corner index (rank over suit) at the top left, and turned at the bottom right. */
function index(c: Canvas, rank: Rank, suit: Suit): void {
  const colour = ink(suit);
  const cx = rank === "10" ? 24 : 22;
  const mark = union([glyph(rank, cx, 13, 28), suitShape(suit, 22, 59, 22)]);
  c.fill(mark, colour);
  c.fill(turned(mark, WIDTH / 2, HEIGHT / 2), colour);
}

/** A crown for a court card, `w` across, its base at `base`. */
function crown(rank: Rank, cx: number, base: number, w: number): Shape {
  const h = w * 0.55;
  const left = cx - w / 2;
  const right = cx + w / 2;
  const top = base - h;
  if (rank === "K") {
    const points: Point[] = [
      [left, base], [left, top + h * 0.25], [left + w * 0.25, top + h * 0.6], [cx, top],
      [right - w * 0.25, top + h * 0.6], [right, top + h * 0.25], [right, base],
    ];
    return union([polygon(points), circle(left, top + h * 0.2, w * 0.07), circle(cx, top - w * 0.03, w * 0.08), circle(right, top + h * 0.2, w * 0.07)]);
  }
  if (rank === "Q") {
    const points: Point[] = [[left + w * 0.08, base], ...arc(cx, base, w * 0.42, h * 0.75, 180, 360), [right - w * 0.08, base]];
    return union([polygon(points), ...[200, 245, 270, 295, 340].map((a) => {
      const [x, y] = arc(cx, base, w * 0.46, h * 0.86, a, a)[0];
      return circle(x, y, w * 0.06);
    })]);
  }
  // The jack's cap: a band with a point.
  return union([
    roundRect(left + w * 0.1, base - h * 0.35, w * 0.8, h * 0.35, h * 0.08),
    polygon([[left + w * 0.18, base - h * 0.3], [cx, top], [right - w * 0.18, base - h * 0.3]]),
    circle(cx, top - w * 0.02, w * 0.07),
  ]);
}

function court(c: Canvas, rank: Rank, suit: Suit): void {
  const colour = ink(suit);
  const tint = suit === "H" || suit === "D" ? hex("#fbe8e6") : hex("#e7ebf3");
  const frame = { x: 44, y: 38, w: WIDTH - 88, h: HEIGHT - 76 };
  c.fill(roundRect(frame.x, frame.y, frame.w, frame.h, 8), colour);
  c.fill(roundRect(frame.x + 3, frame.y + 3, frame.w - 6, frame.h - 6, 6), tint);
  // A pattern of small suits behind, faint.
  const inner = roundRect(frame.x + 3, frame.y + 3, frame.w - 6, frame.h - 6, 6);
  const faint: Rgba = [colour[0], colour[1], colour[2], 34];
  const dots: Shape[] = [];
  for (let row = 0; row < 9; row++) {
    for (let col = 0; col < 5; col++) {
      const x = frame.x + 14 + col * 24 + (row % 2) * 12;
      const y = frame.y + 14 + row * 24;
      dots.push(suitShape(suit, x, y, 9));
    }
  }
  c.fill(clip(union(dots), inner), faint);
  // Double-ended, as court cards are: the top half, then the same turned.
  const half: Shape[] = [
    crown(rank, WIDTH / 2, 92, 46),
    glyph(rank, WIDTH / 2, 98, 34, 0.17),
  ];
  const cx = WIDTH / 2;
  const cy = HEIGHT / 2;
  c.fill(clip(half[0], inner), GOLD);
  c.fill(clip(turned(half[0], cx, cy), inner), GOLD);
  c.fill(half[1], colour);
  c.fill(turned(half[1], cx, cy), colour);
  c.fill(segment([frame.x + 14, cy], [frame.x + frame.w - 14, cy], 2), [colour[0], colour[1], colour[2], 120]);
  c.fill(suitShape(suit, cx - 26, cy - 15, 18), colour);
  c.fill(turned(suitShape(suit, cx - 26, cy - 15, 18), cx, cy), colour);
}

/** The face of `rank` of `suit`, as a PNG. */
export function face(rank: Rank, suit: Suit): Uint8Array {
  const c = blank();
  index(c, rank, suit);
  const colour = ink(suit);
  if (rank === "A") {
    c.fill(suitShape(suit, WIDTH / 2, HEIGHT / 2, suit === "S" ? 92 : 78), colour);
  } else if (rank === "J" || rank === "Q" || rank === "K") {
    court(c, rank, suit);
  } else {
    // The pip area: between the corner indices, top to bottom.
    const area = { x0: 58, x1: WIDTH - 58, y0: 52, y1: HEIGHT - 52 };
    const size = 34;
    for (const [fx, fy] of pips(rank)) {
      const x = area.x0 + fx * (area.x1 - area.x0);
      const y = area.y0 + fy * (area.y1 - area.y0);
      const pip = suitShape(suit, x, y, size);
      // Pips below the middle are upside down, as on printed cards.
      c.fill(fy > 0.5 ? turned(pip, x, y) : pip, colour);
    }
  }
  return c.png();
}

/** The back every face-down card shows, as a PNG. */
export function back(): Uint8Array {
  const c = new Canvas(WIDTH, HEIGHT, ZOOM);
  c.fill(roundRect(0, 0, WIDTH, HEIGHT, RADIUS), EDGE);
  c.fill(roundRect(2, 2, WIDTH - 4, HEIGHT - 4, RADIUS - 2), PAPER);
  const inner = roundRect(12, 12, WIDTH - 24, HEIGHT - 24, 7);
  c.fill(inner, hex("#24567e"));
  // A lattice of thin lines, both ways.
  const lines: Shape[] = [];
  for (let k = -HEIGHT; k < WIDTH + HEIGHT; k += 18) {
    lines.push(segment([k, 0], [k + HEIGHT, HEIGHT], 2.2));
    lines.push(segment([k, HEIGHT], [k + HEIGHT, 0], 2.2));
  }
  c.fill(clip(union(lines), inner), hex("#3f7aa8"));
  // A medallion in the middle: a ring with the four suits.
  const cx = WIDTH / 2;
  const cy = HEIGHT / 2;
  c.fill(ellipse(cx, cy, 52, 52), hex("#24567e"));
  c.fill(clip(ellipse(cx, cy, 46, 46), union([ellipse(cx, cy, 46, 46)])), hex("#f4e9cf"));
  c.fill(ellipse(cx, cy, 40, 40), hex("#24567e"));
  const at: [Suit, number, number][] = [["S", 0, -17], ["H", 17, 0], ["D", 0, 17], ["C", -17, 0]];
  for (const [suit, dx, dy] of at) c.fill(suitShape(suit, cx + dx, cy + dy, 20), hex("#f4e9cf"));
  // And a thin gold rule inside the edge.
  const rule = roundRect(18, 18, WIDTH - 36, HEIGHT - 36, 5);
  const ruleIn = roundRect(20, 20, WIDTH - 40, HEIGHT - 40, 4);
  c.fill({ box: rule.box, inside: (x, y) => rule.inside(x, y) && !ruleIn.inside(x, y) }, hex("#d9b45a"));
  return c.png();
}

/** Every image: its file name and bytes. */
export function all(): [string, Uint8Array][] {
  const out: [string, Uint8Array][] = [["back.png", back()]];
  for (const suit of SUITS) for (const rank of RANKS) out.push([`${rank}${suit}.png`, face(rank, suit)]);
  return out;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const dir = join(dirname(fileURLToPath(import.meta.url)), "..", "assets");
  mkdirSync(dir, { recursive: true });
  let bytes = 0;
  for (const [name, png] of all()) {
    writeFileSync(join(dir, name), png);
    bytes += png.length;
  }
  console.log(`wrote 53 images, ${Math.round(bytes / 1024)} KB, to ${dir}`);
}
