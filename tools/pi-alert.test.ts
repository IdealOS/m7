import assert from "node:assert/strict";
import { test } from "node:test";

import { STORE_SAVE_MS, fewerThreads, moved, nights, overMarks, parseMetrics, report } from "./pi-alert.ts";

const record = (source: string, recorded: string, metrics: Record<string, number>) =>
  JSON.stringify({ schema: 1, sha: "x", date: recorded, recorded, source, subject: "s", metrics });

test("tonight's numbers from tools/pi-metrics.ts's KEY=VALUE lines", () => {
  assert.deepEqual(parseMetrics("pi.drag.move.frame_ms=12.5\n\nbad\npi.mem.used_kib=1000\nx=NaN-ish\n"), {
    "pi.drag.move.frame_ms": 12.5,
    "pi.mem.used_kib": 1000,
  });
});

test("the Pi's nights from the history, oldest first, others' records left out", () => {
  const jsonl = [
    record("pi", "2026-12-12T11:00:00Z", { a: 2 }),
    record("ci", "2026-12-11T11:00:00Z", { a: 99 }),
    "not json",
    record("pi", "2026-12-11T11:00:00Z", { a: 1 }),
  ].join("\n");
  assert.deepEqual(nights(jsonl), [{ a: 1 }, { a: 2 }]);
});

test("a number more than 10% from its median over the last 7 nights, either way", () => {
  const before = [100, 101, 99, 100, 102, 98, 100].map((v) => ({ slow: v, fast: v, steady: v }));
  const out = moved({ slow: 112, fast: 85, steady: 109 }, before);
  assert.deepEqual(
    out.map((m) => [m.key, m.median, Number(m.change.toFixed(2))]),
    [
      ["fast", 100, -0.15],
      ["slow", 100, 0.12],
    ],
  );
});

test("only the last 7 nights count, and fewer than 7 report nothing", () => {
  const old = Array.from({ length: 10 }, () => ({ a: 50 }));
  const recent = Array.from({ length: 7 }, () => ({ a: 100 }));
  assert.deepEqual(moved({ a: 105 }, [...old, ...recent]), [], "the old nights at 50 are past");
  assert.deepEqual(moved({ a: 500 }, recent.slice(1)), [], "6 nights aren't enough");
  assert.deepEqual(moved({ new_number: 5 }, recent), [], "a number the nights don't have");
});

test("the report: a table, or nothing", () => {
  assert.equal(report([]), "");
  const text = report([{ key: "pi.rss.total_kib", tonight: 123456, median: 100000, change: 0.23456 }], "https://run");
  assert.match(text, /^1 of the Pi's numbers moved more than 10% from their median over the last 7 nights \(https:\/\/run\)\./);
  assert.match(text, /\| `pi\.rss\.total_kib` \| 123,456 \| 100,000 \| \+23\.5% \|/);
});

test("a quad shader on fewer threads than the night before, however few nights there are", () => {
  const before = [{ "pi.shader.fs_main.threads": 4, "pi.shader.fs_full.threads": 2, "pi.shader.fs_plain.threads": 4 }];
  const tonight = { "pi.shader.fs_main.threads": 2, "pi.shader.fs_full.threads": 4, "pi.shader.fs_plain.threads": 4, "pi.shader.fs_new.threads": 2 };
  assert.deepEqual(
    fewerThreads(tonight, before).map((m) => [m.key, m.tonight, m.median]),
    [["pi.shader.fs_main.threads", 2, 4]],
    "fs_full went up, fs_plain stayed and fs_new has no night before",
  );
  const seven = Array.from({ length: 7 }, () => ({ "pi.shader.fs_main.threads": 4 }));
  assert.deepEqual(moved({ "pi.shader.fs_main.threads": 2 }, seven), [], "only fewerThreads() reports threads");
});

test("the report: shaders on fewer threads first, alone or with what moved", () => {
  const threads = [{ key: "pi.shader.fs_main.threads", tonight: 2, median: 4, change: -0.5 }];
  const alone = report([], "", threads);
  assert.match(alone, /^1 of the quad shaders run on fewer threads on the Pi's GPU than the night before:/);
  assert.match(alone, /\| `fs_main` \| 2 \| 4 \|/);
  assert.doesNotMatch(alone, /from their median/);
  const both = report([{ key: "pi.rss.total_kib", tonight: 123456, median: 100000, change: 0.23456 }], "", threads);
  assert.ok(both.indexOf("fewer threads") < both.indexOf("from their median"));
});

test("moved: a wait's worst cases need 50%, and what follows the person's use is left out", () => {
  const before = Array.from({ length: 7 }, () => ({ "pi.input.move_ms": 30, "pi.input.move_p99_ms": 50, "pi.store.update_p99_ms": 10, "pi.used.slow_frames": 10, "pi.db.newest50_bytes": 1000 }));
  const tonight = { "pi.input.move_ms": 36, "pi.input.move_p99_ms": 70, "pi.store.update_p99_ms": 16, "pi.used.slow_frames": 90, "pi.db.newest50_bytes": 9000 };
  assert.deepEqual(moved(tonight, before).map((m) => m.key), ["pi.store.update_p99_ms", "pi.input.move_ms"]);
});

test("the stress tests have pass marks, whatever the nights before were", () => {
  const tonight = {
    "pi.stress.busy.input_p99_ms": 64.7,
    "pi.stress.busy.missed_pct": 3,
    "pi.stress.flood.input_p99_ms": 20000,
    "pi.stress.flood.missed_pct": 100,
    "pi.stress.flood.other_request_ms": 45,
  };
  assert.deepEqual(
    overMarks(tonight).map((m) => [m.key, m.tonight, m.median]),
    [
      ["pi.stress.flood.input_p99_ms", 20000, 250],
      ["pi.stress.flood.missed_pct", 100, 25],
    ],
  );
  // Never as a move from a median: 1% missed to 3% is noise.
  const seven = Array.from({ length: 7 }, () => ({ "pi.stress.busy.missed_pct": 1, "pi.stress.busy.input_p99_ms": 20 }));
  assert.deepEqual(moved(tonight, seven), []);
  const text = report([], "", [], overMarks(tonight));
  assert.match(text, /^2 of the stress tests' numbers are over their pass marks/);
  assert.match(text, /\| `pi\.stress\.flood\.input_p99_ms` \| 20000 \| 250 \|/);
  assert.equal(report([], "", [], []), "");
});

test("the longest save has a pass mark, and is never a move from a median (#1433)", () => {
  // One save in thousands: 84 to 1,002 ms over four nights is what the card does.
  const seven = Array.from({ length: 7 }, () => ({ "pi.store.update_worst_ms": 120, "pi.store.create_worst_ms": 130 }));
  const fine = { "pi.store.update_worst_ms": 1001.73, "pi.store.create_worst_ms": 336.66 };
  assert.deepEqual(overMarks(fine), []);
  assert.deepEqual(moved(fine, seven), []);
  // A stall of seconds, as before #1458, is over the mark on its first night.
  const stalled = { "pi.store.update_worst_ms": 4200, "pi.store.create_worst_ms": 336.66 };
  assert.deepEqual(
    overMarks(stalled).map((m) => [m.key, m.tonight, m.median]),
    [["pi.store.update_worst_ms", 4200, STORE_SAVE_MS]],
  );
  const text = report([], "", [], overMarks(stalled));
  assert.match(text, /^1 of the numbers with pass marks are over them/);
  assert.match(text, /\| `pi\.store\.update_worst_ms` \| 4200 \| 2000 \|/);
});
