// The Mouse section's scroll speed and the Keyboard section's key repeat.

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  delayLabel,
  rateLabel,
  repeatDelay,
  repeatRate,
  REPEAT_DELAY_MAX,
  REPEAT_DELAY_MIN,
  REPEAT_RATE_MAX,
  REPEAT_RATE_MIN,
  scrollSpeed,
  SCROLL_SPEED_MAX,
  SCROLL_SPEED_MIN,
  speedLabel,
} from "../src/input.ts";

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

test("key repeat's delay and rate, read as the compositor reads them", () => {
  assert.equal(repeatDelay(undefined), 500, "unset: half a second");
  assert.equal(repeatDelay("long"), 500);
  assert.equal(repeatDelay(250), 250);
  assert.equal(repeatDelay(0), REPEAT_DELAY_MIN);
  assert.equal(repeatDelay(10_000), REPEAT_DELAY_MAX);
  assert.equal(repeatRate(undefined), 30, "unset: 30 a second");
  assert.equal(repeatRate(Number.NaN), 30);
  assert.equal(repeatRate(12), 12);
  assert.equal(repeatRate(0), REPEAT_RATE_MIN);
  assert.equal(repeatRate(500), REPEAT_RATE_MAX);
});

test("key repeat's labels", () => {
  assert.equal(delayLabel(500), "500 ms");
  assert.equal(delayLabel(1250), "1.25 s");
  assert.equal(rateLabel(30), "30 per second");
});
