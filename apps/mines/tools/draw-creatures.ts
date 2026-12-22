// Draw Night Garden's pictures: `node tools/draw-creatures.ts` writes
// assets/<name>.png for each creature (src/garden.ts), and one for a flask of tea.
// They're plain shapes with big eyes, to be told apart at the size of a cell.
//
// The drawing is deterministic, so the PNGs (committed, since the build has no
// step to run this) change only when this file does; test/assets.test.ts checks
// they're up to date. The rasterizer is the Cards app's.

import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { Canvas, circle, ellipse, hex, type Point, polygon, roundRect, type Shape, stroke } from "../../cards/tools/raster.ts";
import { CREATURES, creatureFile, TEA_FILE } from "../src/garden.ts";

/** The pictures are drawn on a grid of 48 by 48, at this many pixels to each. */
const GRID = 48;
const SCALE = 2;
export const SIZE = GRID * SCALE;

/** `shape`, drawn on the grid, at the picture's size. */
const scaled = ({ box: b, inside }: Shape): Shape => ({
  box: { x0: b.x0 * SCALE, y0: b.y0 * SCALE, x1: b.x1 * SCALE, y1: b.y1 * SCALE },
  inside: (x, y) => inside(x / SCALE, y / SCALE),
});

/** `shape` as in a mirror down the middle of the grid. */
const mirrored = ({ box: b, inside }: Shape): Shape => ({
  box: { ...b, x0: GRID - b.x1, x1: GRID - b.x0 },
  inside: (x, y) => inside(GRID - x, y),
});

type Curve = readonly [ax: number, ay: number, bx: number, by: number, x: number, y: number];

/** Points along a line from `from`: each part goes straight to a point, or by a
 * cubic curve with two control points. */
function along(from: Point, ...parts: readonly (Point | Curve)[]): Point[] {
  const out: Point[] = [from];
  for (const p of parts) {
    if (p.length === 2) {
      out.push(p);
      continue;
    }
    const [x0, y0] = out[out.length - 1];
    const [ax, ay, bx, by, x, y] = p;
    for (let i = 1; i <= 16; i++) {
      const t = i / 16;
      const u = 1 - t;
      const mix = (a: number, b: number, c: number, d: number) => u * u * u * a + 3 * u * u * t * b + 3 * u * t * t * c + t * t * t * d;
      out.push([mix(x0, ax, bx, x), mix(y0, ay, by, y)]);
    }
  }
  return out;
}

type Paint = (shape: Shape, color: string) => void;

function eye(paint: Paint, x: number, y: number, r = 2.4): void {
  paint(circle(x, y, r), "#ffffff");
  paint(circle(x + 0.5, y + 0.3, r * 0.5), "#1b1b1b");
}

type Name = (typeof CREATURES)[number];

const PICTURES: Record<Name, (paint: Paint) => void> = {
  Aphid(paint) {
    const legs: Point[][] = [[[14, 30], [9, 36]], [[24, 32], [24, 38]], [[34, 30], [39, 36]], [[18, 16], [13, 8]], [[24, 15], [27, 7]]];
    for (const l of legs) paint(stroke(l, 2), "#7fae4a");
    paint(ellipse(24, 25, 12, 10), "#a6d66b");
    eye(paint, 18, 20);
    eye(paint, 26, 19);
  },
  Ant(paint) {
    const legs: Point[][] = [[[17, 28], [11, 37]], [[24, 28], [24, 38]], [[31, 28], [37, 37]], [[11, 17], [6, 10]], [[15, 16], [16, 8]]];
    for (const l of legs) paint(stroke(l, 2.4), "#8a3f2a");
    paint(circle(13, 22, 7), "#c8623f");
    paint(circle(24, 25, 6), "#b45434");
    paint(ellipse(36, 24, 9, 7.5), "#c8623f");
    eye(paint, 11, 20);
  },
  Snail(paint) {
    paint(polygon(along([5, 38], [41, 38], [41, 32, 35, 31, 29, 31], [14, 31], [12, 31, 11, 28, 11, 23], [7, 23], [5, 29, 5, 33, 5, 38])), "#d9c08a");
    paint(stroke([[8, 23], [5, 14]], 2.4), "#d9c08a");
    paint(stroke([[11, 23], [13, 14]], 2.4), "#d9c08a");
    paint(circle(27, 24, 12), "#b9784a");
    paint(stroke(along([27, 24], [27, 20, 33, 21, 33, 25], [33, 29, 27, 32, 23, 28], [19, 24, 21, 16, 28, 16]), 2.5), "#7a4a2a");
    eye(paint, 5, 13, 2.2);
    eye(paint, 13, 13, 2.2);
  },
  Beetle(paint) {
    const legs: Point[][] = [[[12, 20], [5, 16]], [[11, 28], [4, 28]], [[13, 35], [7, 40]], [[20, 10], [15, 4], [16, 9]]];
    for (const l of legs) {
      paint(stroke(l, 2.6), "#2a5a85");
      paint(mirrored(stroke(l, 2.6)), "#2a5a85");
    }
    paint(ellipse(24, 28, 13, 14), "#3f7fb5");
    paint(stroke([[24, 16], [24, 41]], 2), "#1d3a55");
    paint(circle(24, 13, 6.5), "#2a5a85");
    eye(paint, 21, 12, 2);
    eye(paint, 27, 12, 2);
  },
  Toad(paint) {
    paint(ellipse(24, 30, 19, 12), "#7d9a4a");
    for (const x of [14, 34]) {
      paint(circle(x, 17, 6), "#7d9a4a");
      eye(paint, x, 16, 3.6);
    }
    paint(stroke(along([13, 29], [20, 34, 28, 34, 35, 29]), 2.4), "#4b6128");
    paint(circle(10, 33, 2), "#5f7a35");
    paint(circle(37, 34, 2.4), "#5f7a35");
    paint(circle(24, 22, 1.8), "#5f7a35");
  },
  Mole(paint) {
    paint(polygon(along([6, 42], [6, 22, 12, 10, 24, 10], [36, 10, 42, 22, 42, 42])), "#746c82");
    paint(ellipse(24, 25, 8, 6), "#a39bae");
    paint(circle(24, 22, 3.6), "#ff9aa8");
    eye(paint, 16, 17, 2);
    eye(paint, 32, 17, 2);
    const paw = polygon([[7, 42], [10, 33], [14, 34], [18, 36], [19, 42]]);
    paint(paw, "#ffc4b0");
    paint(mirrored(paw), "#ffc4b0");
  },
  Goose(paint) {
    paint(polygon(along([8, 40], [10, 28, 22, 27, 26, 28], [26, 13], [26, 7, 30, 4, 34, 4], [38, 4, 41, 7, 41, 11], [41, 15, 37, 16, 36, 19], [36, 32], [36, 39, 31, 42, 24, 42], [12, 42])), "#f2f2ee");
    paint(polygon([[40, 8], [48, 12], [40, 15]]), "#f59a2e");
    eye(paint, 35, 10, 2.2);
    paint(stroke(along([13, 35], [18, 37, 22, 36, 26, 32]), 2.4), "#c9c9c2");
  },
  Badger(paint) {
    paint(circle(11, 13, 5), "#55555e");
    paint(circle(37, 13, 5), "#55555e");
    paint(polygon(along([24, 6], [37, 6, 43, 15, 41, 24], [39, 34, 32, 43, 24, 43], [16, 43, 9, 34, 7, 24], [5, 15, 11, 6, 24, 6])), "#f4f4f0");
    const stripe = polygon(along([13, 9], [17, 15, 19, 23, 17, 33], [11, 30, 7, 25, 7, 19], [7, 13, 9, 10, 13, 9]));
    paint(stripe, "#2b2b30");
    paint(mirrored(stripe), "#2b2b30");
    eye(paint, 15, 22, 2.8);
    eye(paint, 33, 22, 2.8);
    paint(ellipse(24, 37, 4.5, 3.4), "#2b2b30");
  },
};

/** A flask, with its cup for a lid, steaming. */
function tea(paint: Paint): void {
  paint(stroke(along([33, 22], [43, 21, 43, 36, 33, 35]), 3), "#9fb0bd");
  paint(roundRect(14, 15, 20, 29, 5), "#d9674e");
  paint(roundRect(14, 25, 20, 6, 0), "#ffe2b8");
  paint(roundRect(16, 9, 16, 7, 2.5), "#c4d0d9");
  paint(stroke(along([24, 7], [21, 5, 27, 3, 24, 1]), 1.8), "#e8eef2");
}

function draw(picture: (paint: Paint) => void): Uint8Array {
  const canvas = new Canvas(SIZE, SIZE);
  picture((shape, color) => canvas.fill(scaled(shape), hex(color)));
  return canvas.png();
}

/** Every image, by file name. */
export function all(): [name: string, png: Uint8Array][] {
  return [...CREATURES.map((c, i): [string, Uint8Array] => [creatureFile(i + 1), draw(PICTURES[c])]), [TEA_FILE, draw(tea)]];
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const dir = join(dirname(fileURLToPath(import.meta.url)), "..", "assets");
  mkdirSync(dir, { recursive: true });
  for (const [name, png] of all()) writeFileSync(join(dir, name), png);
}
