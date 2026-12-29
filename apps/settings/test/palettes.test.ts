// The Colours section's list of palettes.

import assert from "node:assert/strict";
import { test } from "node:test";

import { countOf, stripOf } from "../src/palettes-text.ts";

const palette = (n: number) => ({ name: "p", colors: Array.from({ length: n }, (_, i) => ({ color: `c${i}` })) });

test("a palette's strip is as wide as its room, or shorter for a few colours", () => {
  assert.deepEqual(stripOf(palette(2)), { colors: ["c0", "c1"], w: 16 });
  assert.equal(stripOf(palette(40)).w, 8);
  const many = stripOf(palette(1000));
  assert.deepEqual([many.colors.length, many.w, many.colors[0], many.colors.at(-1)], [80, 4, "c0", "c999"], "from first to last");
  assert.deepEqual(stripOf(palette(1)).colors, ["c0"]);
});

test("how many colours it has", () => {
  assert.equal(countOf(palette(1)), "1 colour");
  assert.equal(countOf(palette(132)), "132 colours");
});
