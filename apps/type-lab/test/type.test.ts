import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";

import { THRESHOLD, drawnFromCurves, ladder, proseLines, px, sweepSize, SWEEP } from "../src/type.ts";

test("the threshold is the compositor's", () => {
  const source = readFileSync(join(import.meta.dirname, "..", "..", "..", "crates", "compositor", "src", "curves.rs"), "utf8");
  const m = source.match(/pub const THRESHOLD: f32 = ([\d.]+);/);
  assert.ok(m, "THRESHOLD in curves.rs");
  assert.equal(Number(m[1]), THRESHOLD);
});

test("text is drawn from curves at the threshold in physical pixels", () => {
  assert.equal(drawnFromCurves(47.9, 1), false);
  assert.equal(drawnFromCurves(48, 1), true);
  assert.equal(drawnFromCurves(24, 2), true);
  assert.equal(drawnFromCurves(23.5, 2), false);
});

test("the sweep goes from the smallest size to the largest and back, crossing the threshold", () => {
  assert.equal(sweepSize(0), SWEEP.from);
  assert.ok(Math.abs(sweepSize(6_000) - SWEEP.to) < 1e-9);
  assert.ok(Math.abs(sweepSize(12_000) - SWEEP.from) < 1e-9);
  const sizes = Array.from({ length: 120 }, (_, i) => sweepSize(i * 50));
  assert.ok(sizes.some((s) => s < THRESHOLD) && sizes.some((s) => s > THRESHOLD));
  for (let i = 1; i < sizes.length; i++) assert.ok(sizes[i] >= sizes[i - 1], "rises for the first half");
});

test("the ladder straddles the threshold at each display scale", () => {
  assert.deepEqual(ladder(1), [46, 47, 47.5, 48, 48.5, 49, 50]);
  assert.deepEqual(ladder(2), [23, 23.5, 23.75, 24, 24.25, 24.5, 25]);
  assert.equal(ladder(1).filter((s) => drawnFromCurves(s, 1)).length, 4);
});

test("prose comes round again for as many lines as asked", () => {
  const lines = proseLines(6);
  assert.equal(lines.length, 6);
  assert.equal(lines[4], lines[0]);
});

test("sizes read as pixels", () => {
  assert.equal(px(48), "48 px");
  assert.equal(px(47.25), "47.3 px");
});
