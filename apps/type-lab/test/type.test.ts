import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";

import { THRESHOLD, curveFrom, drawnBy, drawnFromCurves, ladder, proseLines, px, readout, sweepSize, SWEEP } from "../src/type.ts";

test("the threshold is the compositor's", () => {
  const source = readFileSync(join(import.meta.dirname, "..", "..", "..", "crates", "compositor", "src", "curves.rs"), "utf8");
  const m = source.match(/pub const THRESHOLD: f32 = ([\d.]+);/);
  assert.ok(m, "THRESHOLD in curves.rs");
  assert.equal(Number(m[1]), THRESHOLD);
});

test("text is drawn from curves at the threshold in physical pixels", () => {
  assert.equal(drawnFromCurves(255.9, 1), false);
  assert.equal(drawnFromCurves(256, 1), true);
  assert.equal(drawnFromCurves(128, 2), true);
  assert.equal(drawnFromCurves(127.5, 2), false);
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
  assert.deepEqual(ladder(1), [255, 255.5, 256, 256.5, 257]);
  assert.deepEqual(ladder(2), [127.5, 127.75, 128, 128.25, 128.5]);
  assert.equal(ladder(1).filter((s) => drawnFromCurves(s, 1)).length, 3);
});

test("the curves and atlas switch round-trips through the setting", () => {
  for (const by of ["auto", "curves", "atlas"] as const) assert.equal(drawnBy(curveFrom(by)), by);
  assert.equal(curveFrom("auto"), null, "the compositor's own threshold");
  assert.equal(drawnBy("nonsense"), "auto");
  assert.equal(drawnBy(300), "auto", "another size is still the threshold at work");
});

test("frame times read as the top bar's do", () => {
  assert.equal(readout({ fps: 58, avg_ms: 9.06, max_ms: 14 }), "58 fps · avg 9.1 ms · max 14.0 ms");
  assert.match(readout({ fps: 0, avg_ms: 0, max_ms: 0 }), /^Idle/);
  assert.match(readout(undefined), /waiting/);
});

test("prose comes round again for as many lines as asked", () => {
  const lines = proseLines(6);
  assert.equal(lines.length, 6);
  assert.equal(lines[4], lines[0]);
});

test("sizes read as pixels", () => {
  assert.equal(px(256), "256 px");
  assert.equal(px(47.25), "47.3 px");
});

import { commands, gear, heart, ring, rose, star } from "../src/shapes.ts";

test("shapes are path data the compositor's parser takes", () => {
  const valid = /^[MLHVCSQTAZ0-9 .\-]+$/;
  for (const d of [star(0, 0, 10), ring(0, 0, 10, 5), heart(0, 0, 10), gear(0, 0, 10, 12, 3), rose(0, 0, 10, 3, 100)]) {
    assert.match(d, valid);
    assert.ok(d.startsWith("M") && d.endsWith("Z"), d.slice(0, 40));
    assert.doesNotMatch(d, /NaN|Infinity/);
  }
});

test("a star is one stroke through its points", () => {
  const d = star(100, 100, 50);
  assert.equal(d, "M100 50 L129.39 140.45 L52.45 84.55 L147.55 84.55 L70.61 140.45 Z");
});

test("a rose has as many curves as steps, and the two rings differ only in the hole's winding", () => {
  assert.equal(commands(rose(0, 0, 10, 5, 720)), 721);
  const same = ring(0, 0, 10, 5, true);
  const other = ring(0, 0, 10, 5, false);
  assert.notEqual(same, other);
  assert.equal(same.length, other.length);
});
