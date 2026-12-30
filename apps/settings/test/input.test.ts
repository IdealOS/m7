// The Mouse section's scroll and pointer speeds and the Keyboard section's key repeat.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import {
  delayLabel,
  pointerAccelerates,
  pointerAcceleration,
  pointerSpeed,
  pointerSpeedLabel,
  POINTER_SPEED_MAX,
  POINTER_SPEED_MIN,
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
  TAP_TO_CLICK_KEY,
  tapClicks,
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

test("the pointer's speed, within what the slider sets", () => {
  assert.equal(pointerSpeed(undefined), 0, "unset: the usual speed");
  assert.equal(pointerSpeed("fast"), 0);
  assert.equal(pointerSpeed(Number.NaN), 0);
  assert.equal(pointerSpeed(0.5), 0.5);
  assert.equal(pointerSpeed(-5), POINTER_SPEED_MIN);
  assert.equal(pointerSpeed(5), POINTER_SPEED_MAX);
  assert.ok(POINTER_SPEED_MIN > -1, "never so slow the slider can't be dragged back");
});

test("the pointer speed's label", () => {
  assert.equal(pointerSpeedLabel(0), "Usual");
  assert.equal(pointerSpeedLabel(-0.04), "Usual");
  assert.equal(pointerSpeedLabel(0.30000000000000004), "+0.3");
  assert.equal(pointerSpeedLabel(-0.9), "−0.9");
  assert.equal(pointerSpeedLabel(1), "+1.0");
});

test("the pointer accelerates unless it's flat", () => {
  assert.equal(pointerAccelerates(undefined), true);
  assert.equal(pointerAccelerates("adaptive"), true);
  assert.equal(pointerAccelerates("flat"), false);
  assert.equal(pointerAccelerates(pointerAcceleration(true)), true);
  assert.equal(pointerAccelerates(pointerAcceleration(false)), false);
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

test("a tap clicks unless it's turned off, and Settings may say so", () => {
  assert.deepEqual([undefined, true, false].map(tapClicks), [true, true, false]);
  const { idealos } = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8")) as {
    idealos: { permissions: { type?: string; access?: string[]; filter?: unknown }[] };
  };
  const grant = idealos.permissions.find((p) => p.type === "Setting" && JSON.stringify(p.filter).includes(`"${TAP_TO_CLICK_KEY}"`));
  assert.deepEqual(grant?.access, ["read", "write", "create"]);
});
