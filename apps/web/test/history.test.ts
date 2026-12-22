import assert from "node:assert/strict";
import { test } from "node:test";

import type { Doc } from "@idealos/sdk";
import { dayLabel, historyRows, recordable, recorder, SETTLE_MS, visitOf, type Visit } from "../src/history.ts";

function doc(data: Record<string, unknown>, created = 5, id = "v1"): Doc {
  return { id, type: "PageVisit", created, updated: created, data };
}

/** A local time, as `new Date(y, m, d, h)` gives it. */
const at = (y: number, m: number, d: number, h = 12) => new Date(y, m - 1, d, h).getTime();

test("a document with an address is a visit, opened when it was made", () => {
  assert.deepEqual(visitOf(doc({ url: "https://servo.org/", title: "Servo" }, 42)), {
    id: "v1",
    url: "https://servo.org/",
    title: "Servo",
    at: 42,
  });
  assert.equal(visitOf(doc({ url: "https://servo.org/" }))?.title, "https://servo.org/");
  assert.equal(visitOf(doc({ title: "Nowhere" })), undefined);
});

test("only web pages go in the history", () => {
  assert.ok(recordable("https://servo.org/"));
  assert.ok(recordable("http://example.com"));
  assert.ok(!recordable("about:blank"));
  assert.ok(!recordable("file:///etc/passwd"));
  assert.ok(!recordable("https://"));
});

/** Timers the test runs by hand. */
function fakeTimers() {
  let next = 1;
  const due = new Map<number, () => void>();
  return {
    timers: {
      set: ((fn: () => void) => {
        due.set(next, fn);
        return next++;
      }) as unknown as typeof setTimeout,
      clear: ((id: number) => void due.delete(id)) as unknown as typeof clearTimeout,
    },
    fire() {
      const fns = [...due.values()];
      due.clear();
      for (const fn of fns) fn();
    },
    pending: () => due.size,
  };
}

test("a visit is written once the page settles, with the title it got meanwhile", () => {
  const t = fakeTimers();
  const written: [string, string | undefined][] = [];
  const r = recorder((url, title) => written.push([url, title]), t.timers);
  r.seen("https://a.example/", undefined);
  r.seen("https://b.example/", undefined); // a redirect
  r.seen("https://b.example/", "  B  ");
  assert.equal(t.pending(), 1, "one wait at a time");
  t.fire();
  assert.deepEqual(written, [["https://b.example/", "B"]]);
  assert.ok(SETTLE_MS >= 500);
});

test("the page last written isn't written again: reloads and links within it", () => {
  const t = fakeTimers();
  const written: string[] = [];
  const r = recorder((url) => written.push(url), t.timers);
  r.seen("https://a.example/page", "A");
  t.fire();
  r.seen("https://a.example/page#part", "A");
  r.seen("https://A.example/page", "A");
  t.fire();
  assert.deepEqual(written, ["https://a.example/page"]);
  r.seen("https://b.example/", "B");
  t.fire();
  r.seen("https://a.example/page", "A");
  t.fire();
  assert.deepEqual(written, ["https://a.example/page", "https://b.example/", "https://a.example/page"]);
});

test("blank pages aren't written, and stopping drops the wait", () => {
  const t = fakeTimers();
  const written: string[] = [];
  const r = recorder((url) => written.push(url), t.timers);
  r.seen("about:blank", undefined);
  assert.equal(t.pending(), 0);
  r.seen("https://a.example/", undefined);
  r.stop();
  t.fire();
  assert.deepEqual(written, []);
});

test("days are said from today", () => {
  const now = at(2026, 12, 17, 15);
  assert.equal(dayLabel(at(2026, 12, 17, 1), now, "en-US"), "Today");
  assert.equal(dayLabel(at(2026, 12, 16, 23), now, "en-US"), "Yesterday");
  assert.equal(dayLabel(at(2026, 12, 14), now, "en-US"), "Monday");
  assert.equal(dayLabel(at(2026, 12, 3), now, "en-US"), "December 3");
  assert.equal(dayLabel(at(2025, 11, 30), now, "en-US"), "November 30, 2025");
  assert.equal(dayLabel(at(2026, 12, 18), now, "en-US"), "Today", "a clock put back");
  assert.deepEqual(
    [at(2026, 12, 16), at(2026, 12, 14), at(2026, 12, 3), at(2025, 11, 30)].map((t) => dayLabel(t, now, "de-DE")),
    ["Gestern", "Montag", "3. Dezember", "30. November 2025"],
  );
});

function visit(id: string, url: string, title: string, when: number): Visit {
  return { id, url, title, at: when };
}

test("the list is newest first, under each day, each page once a day", () => {
  const now = at(2026, 12, 17, 15);
  const rows = historyRows(
    [
      visit("1", "https://a.example/", "A", at(2026, 12, 16, 9)),
      visit("2", "https://b.example/", "B", at(2026, 12, 17, 10)),
      visit("3", "https://a.example/#top", "A", at(2026, 12, 17, 11)),
      visit("4", "https://a.example/", "A", at(2026, 12, 17, 12)),
    ],
    "",
    now,
  );
  assert.deepEqual(
    rows.map((r) => (r.kind === "day" ? r.label : r.visit.id)),
    ["Today", "4", "2", "Yesterday", "1"],
  );
});

test("searching keeps the visits with every word in their title or address", () => {
  const now = at(2026, 12, 17, 15);
  const all = [
    visit("1", "https://servo.org/blog", "This month in Servo", at(2026, 12, 17, 9)),
    visit("2", "https://en.wikipedia.org/wiki/Lisbon", "Lisbon", at(2026, 12, 17, 10)),
  ];
  const ids = (q: string) => historyRows(all, q, now).flatMap((r) => (r.kind === "visit" ? [r.visit.id] : []));
  assert.deepEqual(ids("servo"), ["1"]);
  assert.deepEqual(ids("WIKI lisbon"), ["2"]);
  assert.deepEqual(ids("servo lisbon"), []);
  assert.equal(historyRows(all, "nothing", now).length, 0, "no heading without a page under it");
});
