import assert from "node:assert/strict";
import { test } from "node:test";

import { pathBox, parsePath } from "../../../sdk/src/svg.ts";
import {
  aligned,
  bounds, centre, changed, copied, fitText, grouped, heads, merged, outline, patchFor, pathShape, readDrawing, readShape, type Shape, styled, turned, ungrouped, wrap,
} from "../src/shapes.ts";

const rect = (id: string, x: number, y: number, w: number, h: number, more: Partial<Shape> = {}): Shape => ({ id, kind: "rect", x, y, w, h, ...more });
const near = (a: number, b: number, by = 0.01) => assert.ok(Math.abs(a - b) <= by, `${a} is not ${b}`);

/** What db's `update` does with a patch. */
function merge(data: unknown, patch: unknown): unknown {
  if (typeof patch !== "object" || patch === null || Array.isArray(patch)) return patch;
  const out: Record<string, unknown> = typeof data === "object" && data !== null && !Array.isArray(data) ? { ...data } : {};
  for (const [k, v] of Object.entries(patch)) {
    if (v === null) delete out[k];
    else out[k] = merge(out[k], v);
  }
  return out;
}

test("a scaled shape is bigger about its middle, with the same line", () => {
  const s = changed(rect("a", 10, 20, 100, 50, { strokeWidth: 3, radius: 8, rotate: 30 }), { x: 60, scale_x: 2 });
  assert.deepEqual([s.x, s.y, s.w, s.h], [10, 20, 200, 50]);
  assert.deepEqual([s.strokeWidth, s.radius, s.rotate], [3, 8, 30]);
});

test("a path's data is scaled with its box", () => {
  const line = pathShape("M10 10L50 90", { stroke: "#000000" })!;
  assert.deepEqual([line.x, line.y, line.w, line.h, line.d], [10, 10, 40, 80, "M0 0L40 80"]);
  assert.equal(changed(line, { scale_x: 0.5, scale_y: 2 }).d, "M0 0L20 160");
});

test("a flat line has a box to hold", () => {
  const line = pathShape("M0 5L100 5", {})!;
  assert.deepEqual([line.w, line.h], [100, 1]);
  assert.equal(pathShape("M4 4", {}), null);
});

test("moving a point of a turned path leaves the rest where it was", () => {
  const s: Shape = { ...pathShape("M0 0L100 0L100 100L0 100Z", {})!, rotate: 40 };
  // Its first point, pulled out to the left and up.
  const next = changed(s, { d: "M-60 -20L100 0L100 100L0 100Z" });
  assert.deepEqual([next.w, next.h], [160, 120]);
  const on = (shape: Shape, local: readonly [number, number]) => {
    const [cx, cy] = centre(shape);
    const [x, y] = turned([local[0] - shape.w / 2, local[1] - shape.h / 2], shape.rotate ?? 0);
    return [cx + x, cy + y] as const;
  };
  const [was, now] = [on(s, [100, 100]), on(next, [160, 120])];
  near(now[0], was[0]);
  near(now[1], was[1]);
});

test("a rect whose corner moved is a path", () => {
  const s = changed(rect("a", 0, 0, 10, 10, { radius: 2, fill: "#ff0000" }), { d: "M0 0L10 0L20 20L0 10Z" });
  assert.deepEqual([s.kind, s.w, s.h, s.fill, s.radius], ["path", 20, 20, "#ff0000", undefined]);
});

test("rounded corners stop at half the shorter side", () => {
  const b = pathBox(parsePath(outline(rect("a", 0, 0, 40, 20, { radius: 100 }))))!;
  assert.deepEqual([b.x, b.y, b.w, b.h], [0, 0, 40, 20]);
  const e = pathBox(parsePath(outline({ ...rect("a", 0, 0, 40, 20), kind: "ellipse" })))!;
  assert.deepEqual([e.w, e.h], [40, 20]);
});

test("arrowheads are only at an open path's ends", () => {
  const line = pathShape("M0 0L100 0", { arrow: "end", strokeWidth: 2 })!;
  assert.equal(heads(line).match(/M/g)?.length, 1);
  assert.match(heads(line), /L100 0L/);
  assert.equal(heads({ ...line, arrow: "both" }).match(/M/g)?.length, 2);
  assert.equal(heads({ ...line, arrow: "none" }), "");
  assert.equal(heads({ ...line, d: "M0 0L10 0L10 10Z" }), "");
});

test("text keeps the side it's aligned to as it grows", () => {
  const s = fitText({ id: "t", kind: "text", x: 100, y: 0, w: 1, h: 1, text: "Hi", textSize: 20, auto: true, align: "left" });
  const longer = styled(s, { text: "Hi there, everyone" });
  assert.equal(longer.x, 100);
  assert.ok(longer.w > s.w);
  const right: Shape = { ...s, align: "right" };
  const grown = styled(right, { text: "Hi there, everyone" });
  near(grown.x + grown.w, right.x + right.w);
});

test("text pulled by its side wraps, and by its height grows", () => {
  const s = fitText({ id: "t", kind: "text", x: 0, y: 0, w: 1, h: 1, text: "one two three four five", textSize: 20, auto: true });
  const narrow = changed(s, { scale_x: 0.4 });
  assert.deepEqual([narrow.auto, narrow.textSize], [false, 20]);
  assert.ok(narrow.h > s.h);
  const big = changed(s, { scale_x: 2, scale_y: 2 });
  assert.deepEqual([big.auto, big.textSize], [true, 40]);
});

test("words wrap where they fit", () => {
  assert.deepEqual(wrap("a b\nc", 10, 1000), ["a b", "c"]);
  assert.equal(wrap("wide wide wide", 10, 30).length, 3);
  // A word wider than the row is on one of its own.
  assert.deepEqual(wrap("incomprehensible", 10, 5), ["incomprehensible"]);
});

test("the box round turned shapes holds them", () => {
  const b = bounds([rect("a", 0, 0, 100, 0, { rotate: 90 })])!;
  near(b.x, 50);
  near(b.y, -50);
  near(b.h, 100);
  assert.equal(bounds([]), null);
});

test("ungrouping leaves shapes where the group showed them", () => {
  const [a, b] = [rect("a", 10, 10, 20, 20, { strokeWidth: 2 }), rect("b", 50, 30, 40, 20, { rotate: 90 })];
  const g = grouped([a, b])!;
  const back = ungrouped(g);
  assert.deepEqual(back.map((s) => [s.x, s.y, s.w, s.h, s.rotate]), [a, b].map((s) => [s.x, s.y, s.w, s.h, s.rotate]));
  // Twice the size and a quarter turn, about the group's middle.
  const turnedGroup = changed(g, { scale_x: 2, scale_y: 2, rotate: 90 });
  const out = ungrouped(turnedGroup);
  assert.deepEqual([out[0]!.w, out[0]!.h, out[0]!.rotate, out[0]!.strokeWidth], [40, 40, 90, 4]);
  const [mx, my] = centre(g);
  const [ax, ay] = centre(a);
  const [ox, oy] = centre(out[0]!);
  near(ox, mx - (ay - my) * 2);
  near(oy, my + (ax - mx) * 2);
});

test("a group's look goes to its parts, but its fade is its own", () => {
  const g = styled(grouped([rect("a", 0, 0, 1, 1)])!, { fill: "#00ff00", opacity: 0.5 });
  assert.deepEqual([g.opacity, g.fill, g.parts?.[0]?.fill, g.parts?.[0]?.opacity], [0.5, undefined, "#00ff00", undefined]);
  const c = copied(g);
  assert.notEqual(c.id, g.id);
  assert.notEqual(c.parts?.[0]?.id, g.parts?.[0]?.id);
});

test("a patch says only what changed, and makes the same drawing", () => {
  const was = [rect("a", 0, 0, 10, 10, { fill: "#ff0000", radius: 4 }), rect("b", 5, 5, 10, 10), rect("c", 9, 9, 1, 1)];
  const { radius: _, ...square } = was[0]!;
  const now = [was[1]!, { ...square, x: 3 }, rect("d", 1, 1, 2, 2)];
  const first = patchFor([], was)!;
  const patch = patchFor(was, now)!;
  assert.deepEqual(patch, { shapes: { a: { x: 3, radius: null }, c: null, d: { kind: "rect", x: 1, y: 1, w: 2, h: 2 } }, order: ["b", "a", "d"] });
  assert.deepEqual(readDrawing(merge(merge({}, first), patch) as Record<string, unknown>), now);
  assert.equal(patchFor(now, now.map((s) => ({ ...s }))), null);
});

test("the order of a stored shape's fields isn't a change", () => {
  const g = grouped([rect("a", 0, 0, 5, 5, { fill: "#ff0000" })])!;
  const stored = JSON.parse(JSON.stringify({ shapes: { [g.id]: { parts: [{ w: 5, fill: "#ff0000", h: 5, y: 0, kind: "rect", x: 0, id: "a" }], h0: 5, w0: 5, h: 5, w: 5, y: 0, x: 0, kind: "group" } }, order: [g.id] }));
  assert.equal(patchFor([g], readDrawing(stored)), null);
});

test("edits here and on another device both stay", () => {
  const base = [rect("a", 0, 0, 1, 1), rect("b", 0, 0, 1, 1), rect("c", 0, 0, 1, 1)];
  const mine = [{ ...base[0]!, x: 5 }, base[1]!, base[2]!, rect("mine", 0, 0, 1, 1)];
  const theirs = [{ ...base[0]!, y: 9 }, { ...base[1]!, y: 9 }, rect("theirs", 0, 0, 1, 1)];
  const all = merged(base, mine, theirs);
  assert.deepEqual(all.map((s) => [s.id, s.x, s.y]).sort(), [["a", 5, 0], ["b", 0, 9], ["mine", 0, 0], ["theirs", 0, 0]]);
});

test("a document that isn't right shows what it can", () => {
  const data = {
    shapes: {
      a: { kind: "rect", x: 0, y: 0, w: 5, h: 5, dash: "wavy", fill: 3 },
      b: { kind: "blob", x: 0, y: 0, w: 5, h: 5 },
      c: { kind: "ellipse", x: 0, y: 0, w: -4, h: 5 },
      d: { kind: "image", x: 0, y: 0, w: 4, h: 5 },
    },
    order: ["c", "gone", "c", 7],
  };
  assert.deepEqual(readDrawing(data), [{ id: "c", kind: "ellipse", x: 0, y: 0, w: 1, h: 5 }, rect("a", 0, 0, 5, 5)]);
  assert.deepEqual(readDrawing({}), []);
  assert.equal(readShape("x", { kind: "rect", x: "0", y: 0, w: 1, h: 1 }), null);
  assert.deepEqual(readDrawing({ shapes: [], order: ["constructor"] }), []);
});

test("a shape lines up with the box round the rest, turned or not", () => {
  const to = { x: 0, y: 0, w: 100, h: 60 };
  const s: Shape = { id: "a", kind: "rect", x: 30, y: 30, w: 20, h: 10, rotate: 90 };
  const right = bounds([aligned(s, "right", to)])!;
  assert.ok(Math.abs(right.x + right.w - 100) < 0.01);
  const middle = bounds([aligned(s, "middle", to)])!;
  assert.ok(Math.abs(middle.y + middle.h / 2 - 30) < 0.01);
});
