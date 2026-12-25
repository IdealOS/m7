// The Widgets app's model. Run in TZ=America/Los_Angeles (see ../check), so
// local times are fixed.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { AudioStatus, Doc, Sample } from "@idealos/sdk";
import {
  dayOf,
  degrees,
  digitalTime,
  gb,
  handAngles,
  handPath,
  longDate,
  meters,
  newsItem,
  nowPlaying,
  placeOf,
  shortAgo,
  sleepMinutes,
  sleepText,
  todayTasks,
  volumeIcon,
  weatherIcon,
} from "../src/model.ts";

/** Without the narrow no-break space English puts before AM and PM. */
const plain = (s: string) => s.replace(/\u202f/g, " ");

/** 2026-12-18 09:41:30 in Los Angeles. */
const MORNING = new Date(2026, 11, 18, 9, 41, 30).getTime();

const doc = (id: string, data: Record<string, unknown>, created = 0): Doc => ({ id, type: "T", created, updated: created, data });

test("the hands point where a clock's would", () => {
  const a = handAngles(MORNING, false);
  assert.equal(a.minute, 41 * 6, "steps by the minute without seconds");
  assert.equal(a.hour, (9 + 41 / 60) * 30);
  assert.equal(handAngles(MORNING, true).minute, 41.5 * 6, "glides with them");
  assert.equal(handAngles(new Date(2026, 0, 1, 15, 0).getTime(), false).hour, 90, "3 o'clock, at 3");
  assert.equal(handPath(50, 0, 40), "M 50 50 L 50 10", "12 is straight up");
  assert.equal(handPath(50, 90, 40, 10), "M 40 50 L 90 50", "3 is right, with a tail");
});

test("digital time in 12 and 24 hours", () => {
  assert.equal(plain(digitalTime(MORNING, false, false, "en-US")), "9:41 AM");
  assert.equal(plain(digitalTime(MORNING + 12 * 3_600_000, false, true, "en-US")), "9:41:30 PM");
  assert.equal(digitalTime(MORNING, true, true, "en-US"), "09:41:30", "24 hours, though English has 12");
  assert.equal(digitalTime(MORNING, true, false, "de-DE"), "09:41");
  assert.equal(plain(digitalTime(MORNING, false, false, "de-DE")), "9:41 AM", "12 hours, though German has 24");
  const noonish = new Date(2026, 11, 18, 0, 5).getTime();
  assert.equal(plain(digitalTime(noonish, false, false, "en-US")), "12:05 AM", "midnight is 12");
  assert.equal(digitalTime(noonish, true, false, "en-US"), "00:05", "or 00");
  assert.equal(longDate(MORNING, "en-US"), "Friday, December 18");
  assert.equal(longDate(MORNING, "de-DE"), "Freitag, 18. Dezember");
});

test("Today has the open to-dos on for today or due, in order", () => {
  const today = dayOf(MORNING);
  assert.equal(today, "2026-12-18");
  const tasks = todayTasks(
    [
      doc("a", { title: "Later", when: "2026-12-18", order: 3 }),
      doc("b", { title: "Due", deadline: "2026-12-17", order: 1 }),
      doc("c", { title: "Done", when: "2026-12-18", completed: 5 }),
      doc("d", { title: "Tomorrow", when: "2026-12-19" }),
      doc("e", { title: " ", when: "2026-12-01", order: 2 }),
    ],
    today,
  );
  assert.deepEqual(tasks, [
    { id: "b", title: "Due", due: true },
    { id: "e", title: "New To-Do", due: false },
    { id: "a", title: "Later", due: false },
  ]);
});

test("the weather's icon and degrees", () => {
  assert.equal(weatherIcon(0, true), "sun");
  assert.equal(weatherIcon(0, false), "moon");
  assert.equal(weatherIcon(63, true), "cloud-rain");
  assert.equal(weatherIcon(73, true), "cloud-snow");
  assert.equal(weatherIcon(95, true), "cloud-lightning");
  assert.equal(degrees(-0.2, false), "0°");
  assert.equal(degrees(20, true), "68°");
  assert.deepEqual(placeOf({ name: "Eugene", latitude: 44.05, longitude: -123.09, zone: "x" }), { name: "Eugene", latitude: 44.05, longitude: -123.09 });
  assert.equal(placeOf("Eugene"), null);
});

test("what's playing comes from the current queue entry", () => {
  const s = {
    state: "paused",
    queue: [{ id: "t1", title: "So What", artist: "Miles Davis", album: "Kind of Blue", artwork: "ab" }],
    current: 0,
    position: 0,
    at: 0,
    volume: 0.5,
    shuffle: false,
    repeat: "off",
  } as AudioStatus;
  assert.deepEqual(nowPlaying(s), { title: "So What", artist: "Miles Davis — Kind of Blue", artwork: "ab", playing: false });
  assert.equal(nowPlaying({ ...s, current: null }), null);
  assert.equal(nowPlaying(null), null);
  assert.equal(volumeIcon(0), "volume-x");
  assert.equal(volumeIcon(0.9), "volume-2");
});

test("sleep times read as Settings says them", () => {
  assert.equal(sleepMinutes(undefined), 10, "the compositor's default");
  assert.equal(sleepMinutes(0), 0);
  assert.equal(sleepMinutes(-3), 10);
  assert.equal(sleepText(0), "Never");
  assert.equal(sleepText(60), "1 hour");
  assert.equal(sleepText(45), "45 minutes");
  assert.equal(sleepText(120), "2 hours");
});

test("system meters: CPU, memory, GPU only when counted, disk, database and /data", () => {
  const g = 1024 ** 3;
  const s = {
    cpu: { busy: 0.234, cores: [], load: [0, 0, 0] },
    memory: { total: 4 * g, available: 3 * g, used: g, cached: 0, swap_total: 0, swap_used: 0 },
    disks: [{ busy: 0.02 }, { busy: 0.31 }],
    database: { busy: 0.08 },
    volumes: [
      { mount: "/", total: 2 * g, available: g, used: g },
      { mount: "/data", total: 32 * g, available: 20 * g, used: 12 * g },
    ],
  } as unknown as Sample;
  assert.deepEqual(
    meters(s).map((row) => row.map((m) => `${m.label} ${m.text}`)),
    [["CPU 23%"], ["Memory 1.0 GB / 4.0 GB"], ["Disk 31%", "Database 8%"], ["Storage 12 GB / 32 GB"]],
  );
  const stuck = meters({ ...s, database: null } as unknown as Sample)[2]![1];
  assert.deepEqual(stuck, { label: "Database", fraction: 0, text: "–" });
  const withGpu = { ...s, gpu: { driver: "v3d", busy: 0.5, engines: [] } } as unknown as Sample;
  assert.deepEqual(meters(withGpu)[0]![1], { label: "GPU", fraction: 0.5, text: "50%" });
  assert.equal(gb(1.25 * g, "en-US"), "1.3 GB");
  assert.equal(gb(1.25 * g, "de-DE"), "1,3 GB");
});

test("news items and how long ago", () => {
  const item = newsItem(doc("n", { title: "  Hello ", link: "javascript:alert(1)", date: 5 }));
  assert.deepEqual(item, { id: "n", title: "Hello", link: null, date: 5 }, "only web links open");
  assert.equal(newsItem(doc("m", { link: "https://example.com/a" }, 9)).title, "Untitled");
  assert.equal(shortAgo(0, 30_000), "now");
  assert.equal(shortAgo(0, 5 * 60_000), "5m");
  assert.equal(shortAgo(0, 3 * 3600_000), "3h");
  assert.equal(shortAgo(0, 50 * 3600_000), "2d");
});
