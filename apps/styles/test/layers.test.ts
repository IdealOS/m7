// The layer lists of backgrounds, shadows and outlines: hidden ones kept in the
// sheet's text, and what's written back.

import assert from "node:assert/strict";
import test from "node:test";
import {
  BOX_PRESETS, GRADIENT_PRESETS, moved, opacity, OUTLINE_PRESETS, readBackground, readOutlines, readShadows, roomFor, shownLength,
  TEXT_PRESETS, typedLength, withOpacity, writeBackground, writeOutlines, writeShadows,
} from "../src/layers.ts";
import { fits, rules } from "../src/rules.ts";
import { parseColor, printColor } from "../src/values.ts";

test("a shadow list keeps its hidden layers, in their places", () => {
  const text = "/* off 1: 0 0 14px 3px var(--accent) */ 0 1px 2px #0003, inset 0 1px 0 #fff";
  const items = readShadows(text)!;
  assert.deepEqual(items.map((i) => i.hidden), [false, true, false]);
  assert.equal(writeShadows(items), text);
  // Shown again, it's between the two.
  const shown = items.map((i) => ({ ...i, hidden: false }));
  assert.equal(writeShadows(shown), "0 1px 2px #0003, 0 0 14px 3px var(--accent), inset 0 1px 0 #fff");
  // All hidden: there's no shadow, and the list is whole.
  const none = writeShadows(items.map((i) => ({ ...i, hidden: true })));
  assert.match(none, /\*\/ none$/);
  assert.deepEqual(readShadows(none)!.map((i) => i.hidden), [true, true, true]);
  assert.deepEqual(readShadows(""), []);
  assert.deepEqual(readShadows("none"), []);
});

test("what's written with hidden layers is a value the sheet can hold", () => {
  const value = "/* off 0: 0 0 14px red */ /* off 1: 0 0 2px blue */ none";
  assert.ok(fits(value));
  const [rule] = rules(`button { box-shadow: ${value}; color: red; }`);
  assert.deepEqual(rule!.decls.map((d) => [d.name, d.value]), [["box-shadow", value], ["color", "red"]]);
});

test("a comment that isn't a hidden layer, or a mistake, isn't a list to edit", () => {
  assert.equal(readShadows("/* off 0: nonsense */ 0 1px 2px red"), null);
  assert.equal(readShadows("0 red"), null);
  assert.equal(readShadows("inset 0 1px 2px red", undefined, false), null, "a text's can't be inset");
});

test("a background is its gradients and the colour under them", () => {
  const text = "/* off 0: conic-gradient(red, blue) */ linear-gradient(90deg, red, blue), radial-gradient(red, blue) #fff";
  const b = readBackground(text)!;
  assert.deepEqual(b.gradients.map((g) => [g.value.kind, g.hidden]), [["conic", true], ["linear", false], ["radial", false]]);
  assert.equal(printColor(b.color!), "#fff");
  assert.equal(writeBackground(b), text);
  assert.equal(writeBackground({ ...b, gradients: [] }), "#fff");
  assert.equal(writeBackground({ gradients: [], color: null }), "none");
  // Hiding both leaves the colour.
  const off = writeBackground({ ...b, gradients: b.gradients.map((g) => ({ ...g, hidden: true })) });
  assert.match(off, /\*\/ #fff$/);
  assert.equal(printColor(readBackground(off)!.color!), "#fff");
  assert.deepEqual(readBackground("none"), { gradients: [], color: null });
  // A gradient border's two go together.
  assert.equal(readBackground("linear-gradient(#fff, #fff) padding-box, linear-gradient(red, blue) border-box"), null);
});

test("outlines, and what each + offers, are read back as they're written", () => {
  assert.equal(writeOutlines(readOutlines("/* off 0: 1px red */ 2px blue")!), "/* off 0: 1px red */ 2px blue");
  for (const [presets, read, write] of [
    [BOX_PRESETS, readShadows, writeShadows], [TEXT_PRESETS, (t: string) => readShadows(t, undefined, false), writeShadows],
  ] as const) {
    for (const value of Object.values(presets)) {
      const text = write([{ hidden: false, value }]);
      assert.equal(write(read(text)!), text);
    }
  }
  for (const value of Object.values(OUTLINE_PRESETS)) assert.equal(writeOutlines([{ hidden: false, value }]), "2px var(--accent)");
  for (const value of Object.values(GRADIENT_PRESETS)) {
    const text = writeBackground({ gradients: [{ hidden: false, value }], color: null });
    assert.equal(writeBackground(readBackground(text)!), text);
  }
});

test("hidden layers don't count towards the most there can be", () => {
  const items = readShadows("/* off 0: 0 0 1px red */ 0 0 1px red, 0 0 1px red, 0 0 1px red")!;
  assert.ok(roomFor(items, 4));
  assert.ok(!roomFor(items, 3));
  assert.deepEqual(moved(["a", "b", "c"], 0, 2), ["b", "c", "a"]);
  assert.deepEqual(moved(["a", "b", "c"], 2, 0), ["c", "a", "b"]);
});

test("a size typed bare is px, and keeps rem and variables", () => {
  for (const [typed, shown] of [["3", "3"], ["-2px", "-2"], ["0", "0"], ["0.5rem", "0.5rem"], ["var(--gap)", "var(--gap)"]]) {
    assert.equal(shownLength(typedLength(typed!, true)), shown);
  }
  assert.equal(typedLength("-2"), null, "a blur isn't negative");
  assert.equal(typedLength("red"), null);
});

test("a written colour's opacity changes; a variable's can't be told", () => {
  const c = parseColor("#000000")!;
  assert.equal(opacity(c), 100);
  const half = withOpacity(c, 50);
  assert.equal(opacity(half), 50);
  assert.equal(opacity(withOpacity(half, 100)), 100);
  const v = parseColor("var(--accent)")!;
  assert.equal(opacity(v), null);
  assert.equal(withOpacity(v, 50), v);
});
