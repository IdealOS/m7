// Lines drawn by hand as smooth curves: the pencil's many points become the few
// cubics that pass near them (Schneider's method, "An Algorithm for Automatically
// Fitting Digitized Curves", 1990), so its shape is small and its points can be edited.
// And the pen's anchors as a path.

import { type Point, round } from "./shapes.ts";

type Cubic = readonly [Point, Point, Point, Point];

const minus = (a: Point, b: Point): Point => [a[0] - b[0], a[1] - b[1]];
const plus = (a: Point, b: Point, k = 1): Point => [a[0] + b[0] * k, a[1] + b[1] * k];
const dot = (a: Point, b: Point) => a[0] * b[0] + a[1] * b[1];
const far = (a: Point, b: Point) => Math.hypot(a[0] - b[0], a[1] - b[1]);
const unit = (a: Point): Point => {
  const l = Math.hypot(a[0], a[1]);
  return l > 0 ? [a[0] / l, a[1] / l] : [0, 0];
};

function at(c: Cubic, t: number): Point {
  const u = 1 - t;
  const [a, b, d, e] = [u * u * u, 3 * u * u * t, 3 * u * t * t, t * t * t];
  return [a * c[0][0] + b * c[1][0] + d * c[2][0] + e * c[3][0], a * c[0][1] + b * c[1][1] + d * c[2][1] + e * c[3][1]];
}

/** How far along each point is, 0 to 1, by the distance between them. */
function lengths(points: readonly Point[]): number[] {
  const along = [0];
  for (let i = 1; i < points.length; i++) along.push(along[i - 1]! + far(points[i]!, points[i - 1]!));
  const all = along.at(-1)!;
  return along.map((v) => v / all);
}

/** The cubic nearest to `points` in all, leaving by `from` and coming in by `to`. */
function nearest(points: readonly Point[], ts: readonly number[], from: Point, to: Point): Cubic {
  const [first, last] = [points[0]!, points.at(-1)!];
  let [c00, c01, c11, x0, x1] = [0, 0, 0, 0, 0];
  points.forEach((p, i) => {
    const t = ts[i]!;
    const u = 1 - t;
    const [b0, b1, b2, b3] = [u * u * u, 3 * u * u * t, 3 * u * t * t, t * t * t];
    const [a0, a1]: [Point, Point] = [[from[0] * b1, from[1] * b1], [to[0] * b2, to[1] * b2]];
    c00 += dot(a0, a0);
    c01 += dot(a0, a1);
    c11 += dot(a1, a1);
    const rest = minus(p, [first[0] * (b0 + b1) + last[0] * (b2 + b3), first[1] * (b0 + b1) + last[1] * (b2 + b3)]);
    x0 += dot(a0, rest);
    x1 += dot(a1, rest);
  });
  const det = c00 * c11 - c01 * c01;
  const size = far(first, last);
  let [l, r] = Math.abs(det) > 1e-9 ? [(x0 * c11 - x1 * c01) / det, (c00 * x1 - c01 * x0) / det] : [0, 0];
  // Handles that go backwards, or nowhere, make a kink: a third of the way does.
  if (!(l > size * 1e-3) || !(r > size * 1e-3)) l = r = size / 3;
  return [first, plus(first, from, l), plus(last, to, r), last];
}

/** `ts` nudged to where each point is nearest on `c` (one step of Newton's method). */
function closer(points: readonly Point[], ts: readonly number[], c: Cubic): number[] {
  const d1 = [0, 1, 2].map((i): Point => [3 * (c[i + 1]![0] - c[i]![0]), 3 * (c[i + 1]![1] - c[i]![1])]);
  const d2 = [0, 1].map((i): Point => [2 * (d1[i + 1]![0] - d1[i]![0]), 2 * (d1[i + 1]![1] - d1[i]![1])]);
  return ts.map((t, i) => {
    const u = 1 - t;
    const off = minus(at(c, t), points[i]!);
    const v1: Point = plus(plus([d1[0]![0] * u * u, d1[0]![1] * u * u], d1[1]!, 2 * u * t), d1[2]!, t * t);
    const v2: Point = plus([d2[0]![0] * u, d2[0]![1] * u], d2[1]!, t);
    const slope = dot(v1, v1) + dot(off, v2);
    return Math.abs(slope) < 1e-9 ? t : Math.min(1, Math.max(0, t - dot(off, v1) / slope));
  });
}

function fit(points: readonly Point[], from: Point, to: Point, error: number): Cubic[] {
  const [first, last] = [points[0]!, points.at(-1)!];
  if (points.length === 2) {
    const third = far(first, last) / 3;
    return [[first, plus(first, from, third), plus(last, to, third), last]];
  }
  let ts = lengths(points);
  let worst = 0;
  let split = 0;
  for (let i = 0; i < 5; i++) {
    const c = nearest(points, ts, from, to);
    worst = 0;
    points.forEach((p, k) => {
      const d = far(at(c, ts[k]!), p);
      if (d > worst) [worst, split] = [d, k];
    });
    if (worst <= error) return [c];
    if (worst > error * 5) break;
    ts = closer(points, ts, c);
  }
  // Two curves, one each side of the point furthest off, smooth where they meet.
  split = Math.min(points.length - 2, Math.max(1, split));
  const way = unit(minus(points[split - 1]!, points[split + 1]!));
  const through: Point = way[0] === 0 && way[1] === 0 ? unit(minus(points[split - 1]!, points[split]!)) : way;
  return [...fit(points.slice(0, split + 1), from, through, error), ...fit(points.slice(split), [-through[0], -through[1]], to, error)];
}

const text = (p: Point) => `${round(p[0])} ${round(p[1])}`;

/** Path data for a line drawn through `points`, no further than `error` from any. One
 * that ends where it began is closed. "" for a line that goes nowhere. */
export function pencil(points: readonly Point[], error: number): string {
  // Points on top of each other have no direction.
  const p = points.filter((q, i) => i === 0 || far(q, points[i - 1]!) > 1e-6);
  if (p.length < 2) return "";
  // The way it sets off and arrives, over a few points: one is mostly a hand's shake.
  const near = (list: readonly Point[]): Point => {
    const next = list.find((q) => far(q, list[0]!) >= error * 2) ?? list.at(-1)!;
    return unit(minus(next, list[0]!));
  };
  const size = p.reduce((most, q) => Math.max(most, far(q, p[0]!)), 0);
  const shut = p.length > 8 && far(p[0]!, p.at(-1)!) < Math.max(error * 4, size * 0.06) && size > error * 10;
  const line = shut ? [...p.slice(0, -1), p[0]!] : p;
  const curves = fit(line, near(line), near([...line].reverse()), error);
  return `M${text(line[0]!)}${curves.map((c) => `C${text(c[1])} ${text(c[2])} ${text(c[3])}`).join("")}${shut ? "Z" : ""}`;
}

/** A point the pen put down, and how far its handle was pulled out (the one behind is
 * its mirror); none for a corner. */
export interface Anchor {
  readonly p: Point;
  readonly out?: Point;
}

/** The pen's anchors as path data. */
export function pen(anchors: readonly Anchor[], shut: boolean): string {
  const [first] = anchors;
  if (!first) return "";
  const to = (a: Anchor, b: Anchor): string => {
    if (!a.out && !b.out) return `L${text(b.p)}`;
    return `C${text(plus(a.p, a.out ?? [0, 0]))} ${text(plus(b.p, b.out ?? [0, 0], -1))} ${text(b.p)}`;
  };
  const all = shut ? [...anchors, first] : anchors;
  return `M${text(first.p)}${all.slice(1).map((b, i) => to(all[i]!, b)).join("")}${shut ? "Z" : ""}`;
}
