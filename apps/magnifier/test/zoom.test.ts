import assert from "node:assert/strict";
import { test } from "node:test";

import { DEFAULT_ZOOM, keptZoom, step, ZOOMS } from "../src/zoom.ts";

test("zoom goes up and down its steps, and stops at the ends", () => {
  assert.equal(step(8, 1), 12);
  assert.equal(step(8, -1), 6);
  assert.equal(step(32, 1), 32);
  assert.equal(step(2, -1), 2);
  assert.ok(ZOOMS.every((z) => Number.isInteger(z)));
});

test("a window comes back with its zoom, and anything else is the default", () => {
  assert.equal(keptZoom(16), 16);
  for (const odd of [undefined, null, "16", 7, NaN]) assert.equal(keptZoom(odd), DEFAULT_ZOOM);
});
