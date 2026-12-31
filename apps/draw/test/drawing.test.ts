import assert from "node:assert/strict";
import { test } from "node:test";


import { importSvg, parsePath, pathBox } from "../../../sdk/src/svg.ts";
import { pen, pencil } from "../../../sdk/src/curve.ts";
import { edited, joined, redo, start, undo } from "../src/history.ts";
import { fitText, grouped, pathShape, type Point, restacked, type Shape } from "../src/shapes.ts";
import { fromSvg, isSvg, toSvg } from "../src/svg.ts";
import { drawn, FIRST_LOOK, fitView, gridLines, penned, snapped, toDrawing, zoomed } from "../../../sdk/src/shapetools.ts";

const rect = (id: string, x = 0, y = 0, w = 10, h = 10): Shape => ({ id, kind: "rect", x, y, w, h });
const box = (d: string) => pathBox(parsePath(d));

test("each edit is a step to undo, and a run of them is one", () => {
  const [a, b, c, d] = [[rect("a")], [rect("b")], [rect("c")], [rect("d")]];
  let h = start(a);
  h = edited(h, b, "opacity", 0);
  h = edited(h, c, "opacity", 500);
  h = edited(h, d, "opacity", 5000);
  assert.equal(h.past.length, 2);
  h = undo(h);
  assert.equal(h.now, c);
  // What's undone isn't added to.
  h = edited(h, b, "opacity", 5100);
  assert.deepEqual([h.past.length, h.future.length], [2, 0]);
  h = undo(undo(undo(h)));
  assert.equal(h.now, a);
  assert.equal(redo(h).now, c);
  assert.equal(edited(h, a), h);
});

test("shapes go up and down among the others", () => {
  const all = ["a", "b", "c", "d"].map((id) => rect(id));
  const ids = (names: string[], where: Parameters<typeof restacked>[2]) => restacked(all, names, where).map((s) => s.id).join("");
  assert.equal(ids(["b"], "front"), "acdb");
  assert.equal(ids(["b"], "forward"), "acbd");
  assert.equal(ids(["c"], "backward"), "acbd");
  assert.equal(ids(["d", "b"], "back"), "bdac");
  assert.equal(ids(["d"], "forward"), "abcd");
  assert.equal(ids(["a"], "backward"), "abcd");
  assert.equal(restacked(all, ["d"], "front"), all);
});

test("a hand-drawn line is a few curves that pass near its points", () => {
  const points = Array.from({ length: 200 }, (_, i): Point => [i * 2, 60 * Math.sin(i / 25)]);
  const d = pencil(points, 1.5);
  assert.ok((d.match(/C/g)?.length ?? 0) < 14, d);
  // On the curves, close by every point there was.
  const segs = parsePath(d);
  const along: Point[] = [];
  let from: Point = [0, 0];
  for (const s of segs) {
    if (s.to === "C") {
      for (let t = 0; t <= 1; t += 0.01) {
        const u = 1 - t;
        along.push([0, 1].map((k) => u ** 3 * from[k]! + 3 * u * u * t * s.a[k]! + 3 * u * t * t * s.b[k]! + t ** 3 * s.p[k]!) as unknown as Point);
      }
    }
    if (s.to !== "Z") from = s.p;
  }
  for (const p of points) assert.ok(along.some((q) => Math.hypot(q[0] - p[0], q[1] - p[1]) < 3), `${p}`);
});

test("a hand-drawn line that comes back is closed, and a dot is nothing", () => {
  const ring = Array.from({ length: 60 }, (_, i): Point => [100 * Math.cos((i * Math.PI) / 30), 100 * Math.sin((i * Math.PI) / 30)]);
  assert.match(pencil(ring, 1.5), /Z$/);
  assert.equal(pencil([[1, 1]], 1), "");
  assert.equal(pencil([[1, 1], [1, 1]], 1), "");
  assert.match(pencil([[0, 0], [5, 5]], 1), /^M0 0C/);
});

test("the pen's corners are lines and its smooth points curves", () => {
  assert.equal(pen([{ p: [0, 0] }, { p: [10, 0] }, { p: [10, 10] }], true), "M0 0L10 0L10 10L0 0Z");
  assert.equal(pen([{ p: [0, 0] }, { p: [10, 0], out: [5, 5] }], false), "M0 0C0 0 5 -5 10 0");
  assert.equal(penned([{ p: [0, 0] }], false, FIRST_LOOK), null);
  assert.equal(penned([{ p: [0, 0] }, { p: [5, 5] }], false, FIRST_LOOK)?.fill, "none");
});

test("a drag draws, and a click makes one of the usual size", () => {
  const at = (tool: Parameters<typeof drawn>[0], points: Point[], constrain = false) => drawn(tool, points, FIRST_LOOK, constrain, 1);
  const size = (s: Shape | null) => s && [s.x, s.y, s.w, s.h];
  assert.deepEqual(size(at("rect", [[50, 50], [20, 90]])), [20, 50, 30, 40]);
  assert.deepEqual(size(at("ellipse", [[50, 50], [20, 90]], true)), [10, 50, 40, 40]);
  assert.deepEqual(size(at("note", [[90, 90]])), [0, 0, 180, 180]);
  assert.equal(at("line", [[5, 5], [6, 6]]), null);
  assert.equal(at("arrow", [[0, 0], [100, 4]], true)?.d, "M0 0L100.08 0");
  assert.equal(at("arrow", [[0, 0], [100, 4]])?.arrow, "end");
  assert.equal(at("text", [[0, 0]])?.auto, true);
  assert.equal(at("select", [[0, 0], [9, 9]]), null);
});

test("the view goes from the canvas to the drawing and fits it", () => {
  assert.deepEqual(toDrawing({ x: 10, y: 20, zoom: 2 }, 30, 40), [25, 40]);
  const v = fitView({ x: 0, y: 0, w: 2000, h: 100 }, 1096, 500);
  assert.equal(v.zoom, 0.5);
  const middle = toDrawing(v, 548, 250);
  assert.deepEqual(middle, [1000, 50]);
  assert.deepEqual(toDrawing(zoomed(v, 3, 1096, 500), 548, 250), middle);
  assert.equal(fitView({ x: 0, y: 0, w: 5, h: 5 }, 500, 500).zoom, 1);
  assert.deepEqual(snapped([14, 6], 10), [10, 10]);
});

test("the grid covers more than the canvas and never crowds", () => {
  const g = gridLines({ x: 105, y: 0, zoom: 0.1 }, 800, 600, 20);
  assert.ok(g.x <= 105 - 4000 && g.x % 100 === 0);
  assert.ok((g.d.match(/M/g)?.length ?? 0) < 320);
});

test("undoing leaves what was changed elsewhere", () => {
  const [a, b] = [rect("a"), rect("b")];
  const moved = { ...a, x: 50 };
  const base = [moved, b];
  let h = edited(start([a, b]), base);
  const theirs = [moved, { ...b, y: 70 }, rect("c")];
  h = joined(h, base, theirs);
  assert.deepEqual(h.now, theirs);
  assert.equal(h.past.length, 1, "it's no step of its own");
  assert.deepEqual(undo(h).now, [a, theirs[1], theirs[2]]);
  assert.deepEqual(redo(undo(h)).now, theirs);
});

test("shapes written as SVG read back as they were", async () => {
  const shapes: Shape[] = [
    { ...rect("a", 20, 30, 100, 60), fill: "#a5d8ff", stroke: "#1e1e1e", strokeWidth: 2 },
    { ...pathShape("M200 0L300 50", { stroke: "#e03131", strokeWidth: 4, fill: "none" })! },
    fitText({ id: "t", kind: "text", x: 0, y: 200, w: 1, h: 1, text: "Fish & <chips>", textSize: 20, textColor: "#2f9e44", auto: true, align: "left" }),
  ];
  const { text, missed } = toSvg(shapes);
  assert.ok(isSvg(text));
  assert.deepEqual(missed, []);
  const back = fromSvg(await importSvg(text), box);
  assert.deepEqual(back.map((s) => s.kind), ["path", "path", "text"]);
  assert.deepEqual([back[0]!.w, back[0]!.h, back[0]!.fill, back[0]!.strokeWidth], [100, 60, "#a5d8ff", 2]);
  assert.deepEqual([back[2]!.text, back[2]!.textSize, back[2]!.textColor], ["Fish & <chips>", 20, "#2f9e44"]);
  // The gap between two of them is what it was.
  assert.equal(back[1]!.x - back[0]!.x, 180);
  assert.ok(Math.abs(back[2]!.y - back[0]!.y - 170) < 0.5);
});

test("what SVG can't hold is said, and other text isn't SVG", () => {
  const g = grouped([{ ...rect("i"), kind: "image", blob: { $blob: "ab" } }, { ...rect("a"), fill: "linear-gradient(90deg, #ff0000, #0000ff)" }])!;
  const { text, missed } = toSvg([g]);
  assert.equal(missed.length, 2);
  assert.match(text, /fill="#ff0000"/);
  assert.ok(isSvg(`<?xml version="1.0"?>\n<!-- hi -->\n<svg viewBox="0 0 1 1"/>`));
  assert.ok(!isSvg("I like <svg> files"));
});

test("an SVG's clipped parts are kept as they came", async () => {
  const text = `<svg xmlns="http://www.w3.org/2000/svg" width="50" height="40"><clipPath id="c"><circle r="9"/></clipPath><rect clip-path="url(#c)" width="20" height="20"/><rect width="5" height="5"/></svg>`;
  const shapes = fromSvg(await importSvg(text), box);
  assert.deepEqual(shapes.map((s) => [s.kind, s.w, s.h]), [["art", 50, 40], ["path", 5, 5]]);
});
