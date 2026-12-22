// Calendar dates, for the date picker.

import assert from "node:assert/strict";
import { test } from "node:test";

import { agoText, dateTimeText, daysFrom, relativeDay, relativeDayText, dayText, daysInMonth, formatIsoDate, timeText, whenText, isLeapYear, monthGrid, monthNames, parseIsoDate, stepMonth, weekday, weekdayNames } from "../src/date.ts";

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

// Intl's output, with CLDR's narrow space before AM/PM made a plain one (app-host
// keeps it, Node drops it).
const plain = (s: string) => s.replace(/\u202f/g, " ");

test("when something happened: today's time, this year's day, else with the year", () => {
  const now = new Date(2026, 10, 30, 12, 0).getTime();
  const at = (y: number, m: number, d: number, h = 0, mi = 0) => new Date(y, m - 1, d, h, mi).getTime();
  assert.equal(whenText(at(2026, 11, 30, 9, 5), now, "en-GB"), "9:05");
  assert.equal(whenText(at(2026, 11, 28, 9, 5), now, "en-GB"), "28 Nov");
  assert.equal(whenText(at(2025, 3, 4), now, "en-GB"), "4 Mar 2025");
  assert.equal(plain(whenText(at(2026, 11, 30, 14, 5), now, "en-US")), "2:05 PM");
  assert.equal(whenText(at(2026, 11, 28, 9, 5), now, "en-US"), "Nov 28");
  assert.equal(whenText(at(2025, 3, 4), now, "en-US"), "Mar 4, 2025");
  assert.equal(whenText(at(2026, 11, 28), now, "de-DE"), "28. Nov.");
  assert.equal(plain(timeText(at(2026, 1, 1, 14, 0), "en-US")), "2:00 PM");
});

test("days and full moments in the app's language", () => {
  assert.equal(dayText(Date.UTC(2026, 0, 3), "en-GB", "UTC"), "3 Jan 2026");
  assert.equal(dayText(Date.UTC(2026, 0, 3), "en-US", "UTC"), "Jan 3, 2026");
  const t = new Date(2026, 11, 7, 10, 0, 5).getTime();
  assert.equal(dateTimeText(t, "en-GB"), "Mon, 7 Dec 2026, 10:00");
  assert.equal(dateTimeText(t, "en-GB", true), "Mon, 7 Dec 2026, 10:00:05");
  assert.equal(plain(dateTimeText(t, "en-US")), "Mon, Dec 7, 2026, 10:00 AM");
});

test("relative days and times ago, through RelativeTimeFormat", () => {
  assert.deepEqual([-1, 0, 1, 3].map((d) => relativeDayText(d, "en-US")), ["Yesterday", "Today", "Tomorrow", "In 3 days"]);
  assert.equal(relativeDayText(0, "de-DE"), "Heute");
  assert.deepEqual([-2, -1, 0].map((d) => relativeDay(d, "en-US")), ["2 days ago", "yesterday", "today"], "inside a sentence");
  assert.equal(relativeDay(-1, "de-DE"), "gestern");
  const m = 60_000;
  assert.deepEqual(
    [20_000, m, 59 * m, 2 * 60 * m, 25 * 60 * m, 72 * 60 * m].map((t) => agoText(0, t, "en-US")),
    ["now", "1 minute ago", "59 minutes ago", "2 hours ago", "yesterday", "3 days ago"],
  );
  assert.equal(agoText(0, 5 * m, "de-DE"), "vor 5 Minuten");
});

test("days between two times are the calendar's, not 24 hours", () => {
  const at = (month: number, day: number, hour: number) => new Date(2026, month - 1, day, hour).getTime();
  assert.equal(daysFrom(at(12, 17, 23), at(12, 18, 1)), -1, "two hours before, but yesterday");
  assert.equal(daysFrom(at(12, 18, 0), at(12, 18, 23)), 0);
  assert.equal(daysFrom(at(12, 19, 0), at(12, 18, 23)), 1);
  assert.equal(daysFrom(at(3, 1, 0), at(4, 1, 0)), -31, "across a change to summer time");
  assert.equal(daysFrom(at(12, 1, 0), at(10, 1, 0)), 61, "and back");
});
