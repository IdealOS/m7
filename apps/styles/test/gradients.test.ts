// A gradient's stops on the editor's bar, its angle and its middle.

import assert from "node:assert/strict";
import test from "node:test";
import {
  addHandle, angleOf, blend, centreOf, colorAt, flipped, handleAt, handles, isCircle, moveHandle, nameOf, removeHandle, spanOf, stretches,
  turned, withAngle, withCentre, withCircle, withHandles, withKind,
} from "../src/gradients.ts";
import { type Color, type Gradient, parseColor, parseLayers, printGradient } from "../src/values.ts";

const g = (text: string) => parseLayers(text)![0]!.image as Gradient;
const red = parseColor("red")!;
const places = (text: string) => handles(g(text), spanOf(g(text))!).map((h) => h.place);
const bytes = (c: Color) => (c.type === "literal" ? c.rgba : ([0, 0, 0, 255] as const));

test("stops that don't say where are put where the compositor puts them", () => {
  assert.deepEqual(places("linear-gradient(red, lime, blue)"), [0, 50, 100]);
  assert.deepEqual(places("linear-gradient(red, lime 20%, tan, blue)"), [0, 20, 60, 100]);
  // One before the one ahead of it is at it.
  assert.deepEqual(places("linear-gradient(red 60%, lime 20%, blue)"), [60, 60, 100]);
  // Two places are two stops.
  assert.deepEqual(places("linear-gradient(red 0% 30%, blue 30% 100%)"), [0, 30, 30, 100]);
  assert.deepEqual(places("conic-gradient(red, lime 90deg, blue 0.5turn)"), [0, 90, 180]);
  assert.deepEqual(places("conic-gradient(red, lime 25%, blue)"), [0, 25, 100]);
});

test("the bar is in the stops' own unit, if they share one", () => {
  assert.deepEqual(spanOf(g("linear-gradient(red, blue)")), { unit: "%", to: 100 });
  assert.deepEqual(spanOf(g("repeating-linear-gradient(45deg, red 0 8px, blue 8px 16px)")), { unit: "px", to: 20 });
  assert.equal(spanOf(g("linear-gradient(red 8px, blue 50%)")), null);
});

test("a stop moved writes every stop's place, but the ends'", () => {
  const was = g("linear-gradient(90deg, red, lime, tan, blue)");
  const span = spanOf(was)!;
  const to = withHandles(was, moveHandle(handles(was, span), 1, 20), span);
  assert.equal(printGradient(to), "linear-gradient(90deg, red, lime 20%, tan 66.7%, blue)");
  // It stops at its neighbours.
  assert.equal(moveHandle(handles(was, span), 1, 90)[1]!.place, 66.7);
  assert.equal(moveHandle(handles(was, span), 1, -5)[1]!.place, 0);
});

test("stripes in px stay stripes", () => {
  const text = "repeating-linear-gradient(45deg, red 0 8px, blue 8px 16px)";
  const was = g(text);
  const span = spanOf(was)!;
  const same = withHandles(was, handles(was, span), span);
  assert.deepEqual(handles(same, span).map((h) => h.place), [0, 8, 8, 16]);
  assert.equal(same.stops.length, 2);
  const wider = withHandles(was, moveHandle(handles(was, span), 3, 20), span);
  assert.match(printGradient(wider), /blue 8px 20px\)$/);
});

test("a stop can be added, taken out and turned round", () => {
  const was = g("linear-gradient(black, white)");
  const span = spanOf(was)!;
  const { handles: hs, index } = addHandle(handles(was, span), 30, red);
  assert.equal(index, 1);
  assert.equal(printGradient(withHandles(was, hs, span)), "linear-gradient(black, red 30%, white)");
  assert.equal(printGradient(withHandles(was, flipped(hs), span)), "linear-gradient(white, red 70%, black)");
  assert.equal(removeHandle(hs, 1)!.length, 2);
  assert.equal(removeHandle(handles(was, span), 0), null, "two colours at least");
  // A hint goes with the colour beside it.
  const hinted = handles(g("linear-gradient(red, lime, 80%, blue)"), span);
  assert.equal(removeHandle(hinted, 3)!.length, 2);
});

test("a press takes hold of the nearest stop, and one of two together that can move", () => {
  const hs = handles(g("linear-gradient(red 0% 50%, blue 50% 100%)"), { unit: "%", to: 100 });
  assert.equal(handleAt(hs, 98, 3), 3);
  assert.equal(handleAt(hs, 25, 3), null);
  assert.equal(handleAt(hs, 51, 3), 2);
  assert.equal(handleAt(hs, 49, 3), 1);
});

test("an angle is read from every way of writing it, and written back", () => {
  for (const [shape, angle] of [["", 180], ["90deg", 90], ["0.25turn", 90], ["to right", 90], ["to top left", 315], ["to left top", 315]] as const) {
    assert.equal(angleOf(g(`linear-gradient(${shape ? `${shape}, ` : ""}red, blue)`)), angle, shape);
  }
  assert.equal(angleOf(g("radial-gradient(red, blue)")), null);
  assert.equal(printGradient(withAngle(g("linear-gradient(red, blue)"), -45)), "linear-gradient(315deg, red, blue)");
  const conic = g("conic-gradient(from 90deg at 20% 30%, red, blue)");
  assert.equal(angleOf(conic), 90);
  assert.equal(printGradient(withAngle(conic, 45)), "conic-gradient(from 45deg at 20% 30%, red, blue)");
  assert.equal(printGradient(withAngle(conic, 360)), "conic-gradient(at 20% 30%, red, blue)");
  assert.equal(turned(-90), 270);
});

test("the middle and the rings' shape change and keep the rest", () => {
  assert.deepEqual(centreOf(g("radial-gradient(circle at top left, red, blue)")), [0, 0]);
  assert.deepEqual(centreOf(g("radial-gradient(at left, red, blue)")), [0, 50]);
  assert.deepEqual(centreOf(g("radial-gradient(red, blue)")), [50, 50]);
  assert.equal(centreOf(g("radial-gradient(at 10px 20px, red, blue)")), null);
  const r = g("radial-gradient(closest-side, red, blue)");
  assert.equal(printGradient(withCentre(r, 20, 50)), "radial-gradient(closest-side at 20% 50%, red, blue)");
  assert.equal(printGradient(withCircle(r, true)), "radial-gradient(circle closest-side, red, blue)");
  assert.ok(isCircle(g("radial-gradient(40px, red, blue)")));
  assert.ok(!isCircle(r));
});

test("another kind keeps the colours, in units it can have", () => {
  const to = (text: string, kind: Gradient["kind"]) => printGradient(withKind(g(text), kind));
  assert.equal(to("linear-gradient(90deg, red, lime 20%, blue)", "conic"), "conic-gradient(red, lime 20%, blue)");
  assert.equal(to("linear-gradient(red, lime 5px, blue 20px)", "conic"), "conic-gradient(red, lime 25%, blue)");
  assert.equal(to("conic-gradient(from 10deg at 20% 30%, red, lime 90deg, blue)", "radial"), "radial-gradient(at 20% 30%, red, lime 25%, blue)");
  assert.equal(nameOf(g("repeating-linear-gradient(45deg, red, blue)")), "Repeating linear 45°");
  assert.equal(nameOf(g("radial-gradient(red, blue)")), "Radial");
});

test("colours blend as the compositor blends them", () => {
  assert.deepEqual(blend([255, 0, 0, 255], [0, 0, 255, 255], 0.5, ""), [128, 0, 128, 255]);
  // (As browsers show it.)
  assert.deepEqual(blend([255, 0, 0, 255], [0, 0, 255, 255], 0.5, "oklab"), [140, 83, 162, 255]);
  assert.deepEqual(blend([255, 0, 0, 255], [0, 0, 255, 255], 0.5, "oklch"), [186, 0, 194, 255]);
  // A clear colour adds none of its own.
  assert.deepEqual(blend([255, 0, 0, 255], [0, 0, 0, 0], 0.5, ""), [255, 0, 0, 128]);
});

test("the bar has a stretch between stops, and beyond them", () => {
  const was = g("linear-gradient(red 20%, blue 60%)");
  const span = spanOf(was)!;
  const all = stretches(was, handles(was, span), span, bytes);
  assert.deepEqual(all.map((s) => [s.from, s.to, s.colors.length]), [[0, 20, 2], [20, 60, 2], [60, 100, 2]]);
  assert.deepEqual(colorAt(all, 40, ""), [128, 0, 128, 255]);
  assert.deepEqual(colorAt(all, 5, ""), [255, 0, 0, 255]);
  const lab = g("linear-gradient(in oklab, red, blue)");
  assert.equal(stretches(lab, handles(lab, span), span, bytes)[0]!.colors.length, 8);
});
