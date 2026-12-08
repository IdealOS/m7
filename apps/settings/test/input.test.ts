// The Input section's scroll speed.

import assert from "node:assert/strict";
import { test } from "node:test";

import { scrollSpeed, SCROLL_SPEED_MAX, SCROLL_SPEED_MIN, speedLabel } from "../src/input.ts";

test("the scroll speed, read as the compositor reads it", () => {
  assert.equal(scrollSpeed(undefined), 1, "unset: the usual step");
  assert.equal(scrollSpeed("fast"), 1);
  assert.equal(scrollSpeed(Number.NaN), 1);
  assert.equal(scrollSpeed(2.5), 2.5);
  assert.equal(scrollSpeed(0), SCROLL_SPEED_MIN);
  assert.equal(scrollSpeed(99), SCROLL_SPEED_MAX);
});

test("the speed's label", () => {
  assert.equal(speedLabel(1), "1×");
  assert.equal(speedLabel(0.25), "0.25×");
  assert.equal(speedLabel(2.5), "2.5×");
});
