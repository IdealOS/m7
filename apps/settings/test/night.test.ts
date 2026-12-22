import assert from "node:assert/strict";
import { test } from "node:test";

import {
  NIGHT_KEY,
  nightOf,
  scheduleFrom,
  scheduleLabel,
  SCHEDULES,
  timeFrom,
  timeLabel,
  timeOptions,
} from "../src/night.ts";

test("Night Shift is off, 4000 K, 22:00 to 7:00 until a setting says otherwise", () => {
  const def = { schedule: "off", kelvin: 4000, from: 1320, to: 420 };
  for (const v of [undefined, null, true, "sunset", {}]) assert.deepEqual(nightOf(v), def, String(v));
});

test("a setting is read as the compositor reads it, part by part", () => {
  assert.deepEqual(nightOf({ schedule: "times", kelvin: 100, from: 1300, to: 9999 }), {
    schedule: "times",
    kelvin: 2700,
    from: 1300,
    to: 420,
  });
  assert.equal(nightOf({ schedule: "later" }).schedule, "off");
  assert.equal(nightOf({ kelvin: 9000 }).kelvin, 6000);
});

test("each schedule and time reads as a label and back", () => {
  for (const [s] of SCHEDULES) assert.equal(scheduleFrom(scheduleLabel(s)), s);
  assert.equal(timeLabel(1320), "22:00");
  assert.equal(timeFrom("07:30"), 450);
  assert.equal(timeFrom("soon"), undefined);
});

test("times are offered each half hour, with one set some other way", () => {
  assert.equal(timeOptions(420).length, 48);
  const odd = timeOptions(425);
  assert.equal(odd.length, 49);
  assert.equal(odd[odd.indexOf("07:00") + 1], "07:05");
});

test("Settings may write it (its manifest grants it)", async () => {
  const { readFile } = await import("node:fs/promises");
  const manifest = await readFile(new URL("../package.json", import.meta.url), "utf8");
  assert.ok(manifest.includes(JSON.stringify(NIGHT_KEY)));
});
