// The Clock app's model: when alarms ring, timers and the stopwatch, and the
// wakeups set for them. Run in TZ=America/Los_Angeles (see ../check), so
// local times and the summer-time change are fixed.

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  dayLetter,
  daysText,
  elapsed,
  lap,
  lapRows,
  newTimer,
  nextRing,
  parseDuration,
  pauseTimer,
  readAlarm,
  readTimer,
  reconcile,
  resetTimer,
  startStopwatch,
  startTimer,
  STOPPED,
  stopStopwatch,
  stopwatchText,
  timeLeft,
  timerText,
  untilText,
  wanted,
  type Alarm,
} from "../src/clock.ts";

const local = (y: number, mo: number, d: number, h = 0, mi = 0) => new Date(y, mo - 1, d, h, mi).getTime();
const alarm = (a: Partial<Alarm>): Alarm => ({ time: "07:30", label: "", days: [], enabled: true, ...a });

test("a one-off alarm rings at its next time, today or tomorrow", () => {
  // Wednesday 16 December 2026.
  assert.equal(nextRing(alarm({}), local(2026, 12, 16, 6)), local(2026, 12, 16, 7, 30));
  assert.equal(nextRing(alarm({}), local(2026, 12, 16, 7, 30)), local(2026, 12, 17, 7, 30), "not at the very minute");
  assert.equal(nextRing(alarm({ enabled: false }), local(2026, 12, 16, 6)), null);
});

test("a repeating alarm rings on its next day", () => {
  const weekdays = alarm({ days: [1, 2, 3, 4, 5] });
  // Friday evening: Monday morning.
  assert.equal(nextRing(weekdays, local(2026, 12, 18, 20)), local(2026, 12, 21, 7, 30));
  // Sunday only, from a Sunday after the time: a week on.
  assert.equal(nextRing(alarm({ days: [0] }), local(2026, 12, 20, 8)), local(2026, 12, 27, 7, 30));
});

test("a snoozed alarm rings when the snooze ends, then on its days again", () => {
  const a = alarm({ snoozedUntil: local(2026, 12, 16, 7, 39) });
  assert.equal(nextRing(a, local(2026, 12, 16, 7, 31)), local(2026, 12, 16, 7, 39));
  assert.equal(nextRing(a, local(2026, 12, 16, 7, 40)), local(2026, 12, 17, 7, 30));
});

test("an alarm on the morning the clocks go forward rings at the time it says", () => {
  // 8 March 2026, 2 am became 3 am in Los Angeles.
  const at = nextRing(alarm({ time: "07:00" }), local(2026, 3, 7, 22));
  assert.equal(new Date(at!).getHours(), 7);
  assert.equal(at! - local(2026, 3, 7, 22), 8 * 3600_000, "an hour short of the 9 it would be");
});

test("days and how long until, in words", () => {
  assert.equal(daysText([]), "Once");
  assert.equal(daysText([0, 1, 2, 3, 4, 5, 6]), "Every day");
  assert.equal(daysText([5, 1, 2, 3, 4]), "Weekdays");
  assert.equal(daysText([6, 0]), "Weekends");
  assert.equal(daysText([3, 1], "en-US"), "Mon, Wed");
  assert.equal(daysText([3, 1], "de-DE"), "Mo, Mi");
  const letters = (locale: string) => [0, 1, 2, 3, 4, 5, 6].map((d) => dayLetter(d, locale)).join("");
  assert.equal(letters("en-US"), "SMTWTFS");
  assert.equal(letters("de-DE"), "SMDMDFS");
  assert.equal(letters("fr-FR"), "DLMMJVS", "a capital, though French writes the name without");
  const now = local(2026, 12, 16, 0);
  assert.equal(untilText(now + 30_000, now, "en-US"), "in less than a minute");
  assert.equal(untilText(now + 60_000, now, "en-US"), "in 1 minute");
  assert.equal(untilText(now + (7 * 60 + 30) * 60_000, now, "en-US"), "in 7 hours 30 minutes");
  assert.equal(untilText(now + (26 * 60 + 5) * 60_000, now, "en-US"), "in 1 day 2 hours");
});

test("a timer starts, pauses where it was, resumes and resets", () => {
  let t = newTimer(5 * 60_000, "Tea");
  t = startTimer(t, 1000);
  assert.equal(t.endsAt, 1000 + 5 * 60_000);
  assert.equal(timeLeft(t, 61_000), 4 * 60_000);
  t = pauseTimer(t, 61_000);
  assert.deepEqual([t.endsAt, t.left, timeLeft(t, 999_999)], [null, 4 * 60_000, 4 * 60_000]);
  t = startTimer(t, 100_000);
  assert.equal(t.endsAt, 100_000 + 4 * 60_000);
  assert.equal(timeLeft(t, 10_000_000), 0);
  t = resetTimer(t);
  assert.deepEqual([t.endsAt, t.left], [null, 5 * 60_000]);
});

test("lengths of time as they're typed and shown", () => {
  assert.equal(parseDuration("5"), 5 * 60_000);
  assert.equal(parseDuration("1:30"), 90_000);
  assert.equal(parseDuration("1:00:00"), 3600_000);
  assert.equal(parseDuration("90s"), 90_000);
  assert.equal(parseDuration("1h 30m"), 90 * 60_000);
  for (const bad of ["", "0", "abc", "1:75", "5 min"]) assert.equal(parseDuration(bad), null, bad);
  assert.equal(timerText(299_001), "5:00", "rounded up");
  assert.equal(timerText(0), "0:00");
  assert.equal(timerText(3723_000), "1:02:03");
  assert.equal(stopwatchText(62_345), "01:02.34");
  assert.equal(stopwatchText(3662_345), "1:01:02.34");
});

test("the stopwatch counts across stops, and laps are each lap's own length", () => {
  let w = startStopwatch(STOPPED, 0);
  w = lap(w, 10_000);
  w = lap(w, 25_000);
  w = stopStopwatch(w, 30_000);
  assert.equal(elapsed(w, 99_999), 30_000, "stopped");
  w = startStopwatch(w, 100_000);
  assert.equal(elapsed(w, 101_000), 31_000);
  assert.deepEqual(lapRows(w, 101_000), [
    { n: 3, length: 6000, current: true },
    { n: 2, length: 15_000, current: false },
    { n: 1, length: 10_000, current: false },
  ]);
  assert.deepEqual(lapRows(STOPPED, 0), [], "nothing before it starts");
});

test("wakeups: one per alarm that's on and per running timer, changed only where they differ", () => {
  const now = local(2026, 12, 16, 6);
  const want = wanted(
    [
      { id: "a1", data: alarm({}) },
      { id: "a2", data: alarm({ enabled: false }) },
    ],
    [
      { id: "t1", data: startTimer(newTimer(60_000), now) },
      { id: "t2", data: newTimer(60_000) },
    ],
    now,
  );
  assert.deepEqual(want, [
    { key: "alarm:a1", at: local(2026, 12, 16, 7, 30), note: { kind: "alarm", id: "a1" } },
    { key: "timer:t1", at: now + 60_000, note: { kind: "timer", id: "t1" } },
  ]);
  const { set, cancel } = reconcile(want, [
    { key: "alarm:a1", at: local(2026, 12, 16, 7, 30) },
    { key: "timer:t1", at: now },
    { key: "alarm:gone", at: now },
  ]);
  assert.deepEqual(
    set.map((w) => w.key),
    ["timer:t1"],
  );
  assert.deepEqual(cancel, ["alarm:gone"]);
});

test("damaged documents read as something sensible", () => {
  assert.deepEqual(readAlarm({ time: "25:00", days: [1, 9, "x"], enabled: "yes" }), {
    time: "07:00",
    label: "",
    days: [1],
    enabled: true,
    snoozedUntil: null,
  });
  assert.deepEqual(readTimer({ duration: -1 }), { label: "", duration: 60_000, endsAt: null, left: 60_000 });
});
