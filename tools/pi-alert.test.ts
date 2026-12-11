import assert from "node:assert/strict";
import { test } from "node:test";

import { moved, nights, parseMetrics, report } from "./pi-alert.ts";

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
