// Times of day, for the time picker.

import assert from "node:assert/strict";
import { test } from "node:test";

import { addMinutes, clockText, formatIsoTime, hourChoices, hourLabel, minuteSteps, parseIsoTime, parseTypedTime, uses12Hour } from "../src/time.ts";

test("ISO times read and written", () => {
  assert.deepEqual(parseIsoTime("09:30"), { hour: 9, minute: 30 });
  assert.deepEqual(parseIsoTime("23:59:00"), { hour: 23, minute: 59 }, "seconds dropped");
  assert.equal(parseIsoTime("24:00"), null);
  assert.equal(parseIsoTime("9:30"), null, "two digits");
  assert.equal(parseIsoTime(""), null);
  assert.equal(formatIsoTime({ hour: 7, minute: 5 }), "07:05");
});

test("typed times, with or without AM and PM", () => {
  const t = (s: string) => {
    const x = parseTypedTime(s);
    return x ? formatIsoTime(x) : null;
  };
  assert.equal(t("9:30"), "09:30");
  assert.equal(t("21.30"), "21:30");
  assert.equal(t("930"), "09:30");
  assert.equal(t("9"), "09:00");
  assert.equal(t("9pm"), "21:00");
  assert.equal(t(" 9:30 P.M. "), "21:30");
  assert.equal(t("12am"), "00:00");
  assert.equal(t("12 pm"), "12:00");
  assert.equal(t("13pm"), null);
  assert.equal(t("25:00"), null);
  assert.equal(t("9:75"), null);
  assert.equal(t("soon"), null);
});

test("menus: steps, hours and their labels", () => {
  assert.deepEqual(minuteSteps(15), [0, 15, 30, 45]);
  assert.equal(minuteSteps(5).length, 12);
  assert.deepEqual(minuteSteps(0), Array.from({ length: 60 }, (_, i) => i), "at least 1");
  assert.equal(hourChoices(true)[0], 12);
  assert.equal(hourChoices(false).length, 24);
  assert.equal(hourLabel(0, true), "12");
  assert.equal(hourLabel(13, true), "1");
  assert.equal(hourLabel(7, false), "07");
  assert.deepEqual(addMinutes({ hour: 23, minute: 50 }, 20), { hour: 0, minute: 10 });
  assert.deepEqual(addMinutes({ hour: 0, minute: 10 }, -20), { hour: 23, minute: 50 });
});

test("the language says whether to use AM and PM", () => {
  assert.equal(uses12Hour("en-US"), true);
  assert.equal(uses12Hour("en-GB"), false);
  assert.equal(uses12Hour("de-DE"), false);
  assert.equal(clockText({ hour: 21, minute: 5 }, "en-US"), "9:05 PM");
  assert.equal(clockText({ hour: 21, minute: 5 }, "en-GB"), "21:05");
});
