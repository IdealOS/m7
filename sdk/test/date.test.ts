// Calendar dates, for the date picker.

import assert from "node:assert/strict";
import { test } from "node:test";

import { daysInMonth, formatIsoDate, isLeapYear, monthGrid, monthNames, parseIsoDate, stepMonth, weekday, weekdayNames } from "../src/date.ts";

test("ISO dates read and written, with or without a year", () => {
  assert.deepEqual(parseIsoDate("1990-04-12"), { year: 1990, month: 4, day: 12 });
  assert.deepEqual(parseIsoDate("--04-12"), { month: 4, day: 12 });
  assert.equal(formatIsoDate({ year: 1990, month: 4, day: 12 }), "1990-04-12");
  assert.equal(formatIsoDate({ month: 4, day: 2 }), "--04-02");
  assert.equal(parseIsoDate(""), null);
  assert.equal(parseIsoDate("04-12"), null, "a year or -- is needed");
  assert.equal(parseIsoDate("1990-13-01"), null);
  assert.equal(parseIsoDate("1990-04-31"), null, "April has 30 days");
  assert.equal(parseIsoDate("1990-02-29"), null);
  assert.deepEqual(parseIsoDate("2000-02-29"), { year: 2000, month: 2, day: 29 });
  assert.deepEqual(parseIsoDate("--02-29"), { month: 2, day: 29 }, "any year may be a leap year");
});

test("month lengths and leap years", () => {
  assert.ok(isLeapYear(2000) && isLeapYear(2024));
  assert.ok(!isLeapYear(1900) && !isLeapYear(2026));
  assert.equal(daysInMonth(2, 2026), 28);
  assert.equal(daysInMonth(2), 29);
  assert.equal(daysInMonth(9, 2026), 30);
  assert.equal(daysInMonth(12, 2026), 31);
});

test("a month's calendar starts on its first day's weekday, from Monday", () => {
  assert.equal(weekday(2026, 12, 1), 1, "1 December 2026 is a Tuesday");
  const dec = monthGrid(12, 2026);
  assert.equal(dec.length, 42);
  assert.deepEqual(dec.slice(0, 3), [0, 1, 2]);
  assert.equal(dec[31], 31);
  assert.equal(dec[32], 0);
  const anyYear = monthGrid(2);
  assert.deepEqual(anyYear.slice(0, 2), [1, 2], "without a year, from Monday");
  assert.equal(anyYear[28], 29);
});

test("stepping months crosses years", () => {
  assert.deepEqual(stepMonth(12, 2026, 1), [1, 2027]);
  assert.deepEqual(stepMonth(1, 2026, -1), [12, 2025]);
  assert.deepEqual(stepMonth(1, undefined, -1), [12, undefined]);
  assert.deepEqual(stepMonth(5, 2026, 14), [7, 2027]);
});

test("month and weekday names come from Intl, in the language asked for", () => {
  assert.deepEqual(monthNames("en-US").slice(0, 3), ["January", "February", "March"]);
  assert.equal(monthNames("en-US").length, 12);
  assert.equal(monthNames("de-DE")[2], "März");
  assert.deepEqual(weekdayNames("en-US"), ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]);
  assert.equal(weekdayNames("de-DE")[0], "Mo");
});
