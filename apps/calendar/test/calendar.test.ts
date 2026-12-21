import assert from "node:assert/strict";
import { test } from "node:test";

import type { Doc } from "@idealos/sdk";
import {
  agenda,
  allDayOn,
  byDay,
  columnTitle,
  dayName,
  dayLayout,
  hourText,
  weekDays,
  weekTitle,
  calOf,
  daysOf,
  dayTitle,
  draftData,
  draftOf,
  moveStart,
  newDraft,
  oneLine,
  withoutNulls,
  eventOf,
  isOn,
  isWebLink,
  monthCells,
  notesText,
  personText,
  responseText,
  syncText,
  timeText,
  todayIn,
  weeksIn,
} from "../src/calendar.ts";

const doc = (id: string, type: string, data: Record<string, unknown>): Doc => ({ id, type, created: 0, updated: 0, data });
const ms = (iso: string) => Date.parse(iso);
const timed = (id: string, start: string, end: string, extra: Record<string, unknown> = {}) =>
  eventOf(doc(id, "Event", { calendar: "c", eventId: id, title: id, start, end, startMs: ms(start), endMs: ms(end), ...extra }));
const allDay = (id: string, start: string, end: string) =>
  eventOf(doc(id, "Event", { calendar: "c", eventId: id, title: id, allDay: true, start, end, startMs: ms(`${start}T00:00:00Z`), endMs: ms(`${end}T00:00:00Z`) }));
const day = (s: string) => Temporal.PlainDate.from(s);

test("documents read with defaults for what's missing or odd", () => {
  const c = calOf(doc("1", "Calendar", { calendarId: "you@example.com", color: "red", primary: true }));
  assert.deepEqual(c, { id: "1", calendarId: "you@example.com", name: "you@example.com", color: "#4f8fe8", primary: true, hidden: false, error: "", writable: false });
  assert.equal(calOf(doc("1", "Calendar", { access: "writer" })).writable, true);
  const e = eventOf(doc("2", "Event", { title: 5, startMs: 10, endMs: 3, attendees: [{ email: "a@x", response: "accepted", self: true }, { name: "no address" }] }));
  assert.equal(e.title, "");
  assert.equal(e.endMs, 10, "never ends before it starts");
  assert.deepEqual(e.attendees, [{ email: "a@x", response: "accepted", self: true }]);
});

test("an event's days are in the device's time zone", () => {
  // 23:30 UTC on the 11th is already the 12th in Tokyo, still the 11th in Los Angeles.
  const late = timed("late", "2026-12-11T23:30:00Z", "2026-12-12T00:30:00Z");
  assert.deepEqual(daysOf(late, "UTC").map(String), ["2026-12-11", "2026-12-12"]);
  assert.deepEqual(daysOf(late, "Asia/Tokyo").map(String), ["2026-12-12", "2026-12-12"]);
  assert.deepEqual(daysOf(late, "America/Los_Angeles").map(String), ["2026-12-11", "2026-12-11"]);
  // Ending at midnight ends the day before.
  const evening = timed("eve", "2026-12-11T20:00:00Z", "2026-12-12T00:00:00Z");
  assert.deepEqual(daysOf(evening, "UTC").map(String), ["2026-12-11", "2026-12-11"]);
  // All day: dates, whatever the zone; the end is the day after the last.
  const trip = allDay("trip", "2026-12-24", "2026-12-27");
  assert.deepEqual(daysOf(trip, "Asia/Tokyo").map(String), ["2026-12-24", "2026-12-26"]);
  assert.ok(isOn(trip, day("2026-12-25"), "UTC") && !isOn(trip, day("2026-12-27"), "UTC"));
});

test("a day lists all-day events first, then by time", () => {
  const events = [
    timed("b", "2026-12-11T15:00:00Z", "2026-12-11T16:00:00Z"),
    timed("a", "2026-12-11T09:00:00Z", "2026-12-11T09:15:00Z"),
    allDay("z", "2026-12-10", "2026-12-12"),
  ];
  const days = byDay(events, "UTC");
  assert.deepEqual(days.get("2026-12-11")!.map((e) => e.id), ["z", "a", "b"]);
  assert.deepEqual(days.get("2026-12-10")!.map((e) => e.id), ["z"]);
  const groups = agenda(events, day("2026-12-11"), 30, "UTC");
  assert.deepEqual(groups.map((g) => [g.day.toString(), g.events.length]), [["2026-12-11", 3]], "from the day on, only days with events");
});

test("a month shows six weeks from a Monday, and knows how many it needs", () => {
  const cells = monthCells(day("2026-12-11"));
  assert.equal(cells.length, 42);
  assert.equal(cells[0]!.toString(), "2026-11-30", "the Monday before the 1st (a Tuesday)");
  assert.equal(cells[0]!.dayOfWeek, 1);
  assert.equal(weeksIn(day("2026-12-01")), 5);
  assert.equal(weeksIn(day("2027-02-01")), 4, "February 2027 starts on a Monday");
  assert.equal(weeksIn(day("2026-08-01")), 6, "August 2026 starts on a Saturday");
});

test("times are written as a person would say them", () => {
  const e = timed("m", "2026-12-11T09:30:00Z", "2026-12-11T10:00:00Z");
  assert.equal(timeText(e, "UTC", "en-US"), "9:30 AM – 10:00 AM");
  assert.equal(timeText(e, "UTC", "en-GB"), "9:30 – 10:00");
  assert.equal(timeText(allDay("d", "2026-12-24", "2026-12-25"), "UTC", "en-US"), "All day");
  assert.equal(timeText(allDay("t", "2026-12-24", "2026-12-27"), "UTC", "en-US"), "Dec 24 – Dec 26");
  const night = timed("n", "2026-12-11T22:00:00Z", "2026-12-12T02:00:00Z");
  assert.equal(timeText(night, "UTC", "en-US"), "Dec 11, 10:00 PM – Dec 12, 2:00 AM");
  const t = day("2026-12-11");
  assert.match(dayTitle(t, t, "en-US"), /^Today · Friday, December 11$/);
  assert.match(dayTitle(day("2026-12-12"), t, "en-US"), /^Tomorrow/);
  assert.equal(dayTitle(day("2027-01-04"), t, "en-US"), "Monday, January 4, 2027");
  assert.equal(todayIn(ms("2026-12-11T23:30:00Z"), "Asia/Tokyo").toString(), "2026-12-12");
});

test("notes lose their HTML, people say how they answered, and only web links open", () => {
  assert.equal(notesText("Plain\ntext "), "Plain\ntext");
  assert.equal(notesText("Agenda:<br>1. <b>Month</b> &amp; list<ul><li>One</li><li>Two</li></ul>"), "Agenda:\n1. Month & list• One\n• Two");
  assert.equal(responseText({ email: "a", response: "tentative" }), "Maybe");
  assert.equal(responseText({ email: "a", response: "needsAction" }), "");
  assert.equal(personText({ email: "sam@x", name: "Sam", organizer: true }), "Sam (organizer)");
  assert.equal(personText({ email: "me@x", self: true, optional: true }), "me@x (you, optional)");
  assert.ok(isWebLink("https://meet.google.com/abc"));
  assert.ok(!isWebLink("javascript:alert(1)") && !isWebLink("file:///etc/passwd"));
});

test("the sync line says how it went", () => {
  const now = ms("2026-12-11T12:00:00Z");
  assert.equal(syncText(undefined, 0, now), "No Google account is connected.");
  assert.equal(syncText(doc("a", "MailAccount", { address: "x" }), 0, now), "Calendars haven't synced yet.");
  assert.match(syncText(doc("a", "MailAccount", { calendar: { error: "maild may not read calendars yet: sign in again" } }), 0, now), /sign in again/);
  assert.equal(syncText(doc("a", "MailAccount", { calendar: { count: 2, synced: now - 120_000 } }), 2, now), "2 events, synced 2 minutes ago");
});

test("an event edited comes back as the same fields, in the device's time zone", () => {
  const la = "America/Los_Angeles";
  const e = timed("a", "2026-12-11T17:30:00Z", "2026-12-11T18:15:00Z");
  const d = draftOf(e, la);
  assert.deepEqual([d.startDate, d.startTime, d.endDate, d.endTime], ["2026-12-11", "09:30", "2026-12-11", "10:15"]);
  const r = draftData({ ...d, title: "  Standup ", location: " ", notes: "Bring tea" }, la);
  assert.ok(r.ok);
  assert.deepEqual(r.data, {
    title: "Standup",
    location: null,
    notes: "Bring tea",
    allDay: null,
    start: "2026-12-11T09:30:00-08:00",
    end: "2026-12-11T10:15:00-08:00",
    startMs: ms("2026-12-11T17:30:00Z"),
    endMs: ms("2026-12-11T18:15:00Z"),
    timeZone: la,
  });
  assert.deepEqual(Object.keys(withoutNulls(r.data)).sort(), ["end", "endMs", "notes", "start", "startMs", "timeZone", "title"]);
  // In summer the offset is -07:00.
  const july = draftData({ ...d, startDate: "2026-07-01", endDate: "2026-07-01" }, la);
  assert.ok(july.ok && july.data.start === "2026-07-01T09:30:00-07:00");
});

test("all-day events keep the day after their last as their end", () => {
  const trip = allDay("t", "2026-12-24", "2026-12-27");
  const d = draftOf(trip, "Europe/Lisbon");
  assert.deepEqual([d.startDate, d.endDate], ["2026-12-24", "2026-12-26"], "the last day shown");
  const r = draftData(d, "Europe/Lisbon");
  assert.ok(r.ok);
  assert.equal(r.data.end, "2026-12-27");
  assert.equal(r.data.endMs, ms("2026-12-27T00:00:00Z"));
  assert.equal(r.data.timeZone, null);
  const one = draftData({ ...d, endDate: d.startDate }, "Europe/Lisbon");
  assert.ok(one.ok && one.data.end === "2026-12-25", "one day");
});

test("drafts refuse an end before the start, and moving the start keeps the length", () => {
  const tz = "Europe/London";
  const d = newDraft(day("2026-12-20"), "c", ms("2026-12-11T12:00:00Z"), tz);
  assert.deepEqual([d.startDate, d.startTime, d.endTime], ["2026-12-20", "09:00", "10:00"], "9:00 on another day");
  const today = newDraft(day("2026-12-11"), "c", ms("2026-12-11T12:20:00Z"), tz);
  assert.deepEqual([today.startTime, today.endTime], ["13:00", "14:00"], "the next whole hour today");
  const late = newDraft(day("2026-12-11"), "c", ms("2026-12-11T23:10:00Z"), tz);
  assert.deepEqual([late.startDate, late.startTime, late.endDate, late.endTime], ["2026-12-12", "00:00", "2026-12-12", "01:00"]);
  const back = draftData({ ...d, endTime: "08:00" }, tz);
  assert.deepEqual(back, { ok: false, error: "It ends before it starts." });
  assert.equal(draftData({ ...d, startTime: "nine" }, tz).ok, false);
  const moved = moveStart({ ...d, endTime: "11:30" }, "2026-12-20", "23:00", tz);
  assert.deepEqual([moved.endDate, moved.endTime], ["2026-12-21", "01:30"], "2.5 hours, past midnight");
  const days = moveStart({ ...d, allDay: true, endDate: "2026-12-22" }, "2026-12-30", "09:00", tz);
  assert.equal(days.endDate, "2027-01-01");
});

test("a week runs Monday to Sunday and is titled by its ends", () => {
  const days = weekDays(day("2026-12-03"));
  assert.deepEqual([days[0]!.toString(), days[6]!.toString()], ["2026-11-30", "2026-12-06"]);
  assert.equal(weekDays(day("2026-11-30"))[0]!.toString(), "2026-11-30", "a Monday starts its own week");
  assert.equal(weekTitle(days, "en-US"), "Nov 30 – Dec 6, 2026");
  assert.equal(weekTitle(weekDays(day("2026-12-09")), "en-US"), "Dec 7 – Dec 13, 2026");
  assert.equal(weekTitle(weekDays(day("2026-12-31")), "en-GB"), "28 Dec 2026 – 3 Jan 2027");
  assert.equal(columnTitle(day("2026-11-30"), "en-US"), "Mon 30");
  assert.equal(hourText(9, "en-US"), "9 AM");
  assert.equal(hourText(21, "en-GB"), "21");
});

test("timed events are placed by the clock, overlapping ones side by side", () => {
  const tz = "UTC";
  const on = day("2026-12-11");
  const at = (id: string, s: string, e: string) => timed(id, `2026-12-11T${s}:00Z`, `2026-12-11T${e}:00Z`);
  const placed = dayLayout(
    [
      at("standup", "09:00", "09:15"),
      at("review", "09:00", "11:00"),
      at("coffee", "10:00", "10:30"),
      at("lunch", "12:00", "13:00"),
      timed("late", "2026-12-11T23:00:00Z", "2026-12-12T01:00:00Z"),
      timed("early", "2026-12-10T22:00:00Z", "2026-12-11T02:00:00Z"),
      timed("other day", "2026-12-12T09:00:00Z", "2026-12-12T10:00:00Z"),
      allDay("trip", "2026-12-11", "2026-12-12"),
    ],
    on,
    tz,
  );
  const by = Object.fromEntries(placed.map((p) => [p.event.id, [p.top, p.bottom, p.lane, p.lanes]]));
  assert.deepEqual(Object.keys(by).sort(), ["coffee", "early", "late", "lunch", "review", "standup"]);
  // The longer of two starting together goes first; the short standup is drawn 20 minutes tall.
  assert.deepEqual(by.review, [540, 660, 0, 2]);
  assert.deepEqual(by.standup, [540, 560, 1, 2]);
  assert.deepEqual(by.coffee, [600, 630, 1, 2], "the standup's lane is free again by ten");
  assert.deepEqual(by.lunch, [720, 780, 0, 1], "a run of its own");
  assert.deepEqual(by.late, [1380, 1440, 0, 1], "cut at midnight");
  assert.deepEqual(by.early, [0, 120, 0, 1], "from midnight");
});

test("the all-day strip has all-day events and timed ones over the whole day", () => {
  const tz = "UTC";
  const list = allDayOn(
    [allDay("trip", "2026-12-10", "2026-12-13"), timed("flight", "2026-12-10T20:00:00Z", "2026-12-12T06:00:00Z"), timed("lunch", "2026-12-11T12:00:00Z", "2026-12-11T13:00:00Z")],
    day("2026-12-11"),
    tz,
  );
  assert.deepEqual(list.map((e) => e.id), ["trip", "flight"]);
});

test("a month day's control is named by its day and how many events it has", () => {
  assert.equal(dayName(day("2026-12-02"), 0, "en-US"), "Wednesday, December 2");
  assert.equal(dayName(day("2026-12-02"), 3, "en-US"), "Wednesday, December 2, 3 events");
  assert.equal(dayName(day("2026-12-02"), 1, "en-US"), "Wednesday, December 2, 1 event");
});

test("a place takes one line in a row", () => {
  assert.equal(oneLine("Faith Center\n1 Main St, Eugene\n"), "Faith Center, 1 Main St, Eugene");
  assert.equal(oneLine("Room 2"), "Room 2");
});
