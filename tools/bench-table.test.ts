import assert from "node:assert/strict";
import { test } from "node:test";

import { ROWS, change, parse, table } from "./bench-table.ts";

/** A line of gungraun's JSON output for one benchmark. */
function line(kind: string, id: string, now: number, main?: number, regressed = false): string {
  const values = main === undefined ? { new: now } : { new: now, old: main };
  return JSON.stringify({
    function_name: kind,
    id,
    profiles: [
      {
        tool: "Callgrind",
        data: { total: { metrics: { Ir: { values } }, regressions: regressed ? [{ Soft: {} }] : [] } },
      },
    ],
  });
}

test("each benchmark's instructions, now and main's, from gungraun's JSON lines", () => {
  const text = [line("normalize", "mail_a", 110, 100, true), "", line("resize", "perf_b", 50)].join("\n");
  assert.deepEqual(parse(text), [
    { name: "mail_a", kind: "normalize", now: 110, main: 100, regressed: true },
    { name: "perf_b", kind: "resize", now: 50, main: undefined, regressed: false },
  ]);
  assert.deepEqual(parse(JSON.stringify({ id: "x", profiles: [] })), [], "no instructions, no row");
});

test("the change from main's count", () => {
  assert.equal(change({ name: "a", kind: "k", now: 103, main: 100, regressed: false })?.toFixed(2), "0.03");
  assert.equal(change({ name: "a", kind: "k", now: 103, regressed: false }), undefined);
});

test("changes biggest first, the regressed in bold, small ones left out, and each kind's total", () => {
  const out = table(
    parse(
      [
        line("normalize", "mail_a", 1040, 1000, true),
        line("normalize", "mail_b", 980, 1000),
        line("normalize", "mail_c", 1002, 1000),
        line("resize", "perf_d", 500),
      ].join("\n"),
    ),
  );
  assert.match(out, /4 benchmarks, \*\*1 over the limit\*\*, 2 changed by 0.5% or more against main's, 1 new\./);
  const rows = out.split("\n").filter((l) => l.startsWith("| normalize mail"));
  assert.deepEqual(rows, [
    "| normalize mail_a | 1,000 | 1,040 | **+4.00%** |",
    "| normalize mail_b | 1,000 | 980 | −2.00% |",
  ]);
  assert.match(out, /\| normalize \| 3 \| 3,000 \| 3,022 \| \+0\.73% \|/);
  assert.match(out, /\| resize \| 1 \| {2}\| 500 \| {2}\|/, "nothing to compare a new one with");
});

test("a first run is the new baseline; a run that wrote nothing says so", () => {
  assert.match(table(parse(line("normalize", "a", 5))), /no counts from main to compare with/);
  assert.match(table([]), /No benchmarks ran/);
});

test("at most ROWS changes", () => {
  const many = Array.from({ length: ROWS + 3 }, (_, i) => line("normalize", `p${i}`, 200 + i, 100)).join("\n");
  const out = table(parse(many));
  assert.equal(out.split("\n").filter((l) => l.startsWith("| normalize p")).length, ROWS);
  assert.match(out, /and 3 more\./);
});

test("one over the limit is shown first, however much bigger the other changes are", () => {
  const big = Array.from({ length: ROWS + 5 }, (_, i) => line("resize", `p${i}`, 50, 100));
  const out = table(parse([...big, line("resize", "slow", 1032, 1000, true)].join("\n")));
  const rows = out.split("\n").filter((l) => /^\| resize (p\d+|slow) \|/.test(l));
  assert.equal(rows[0], "| resize slow | 1,000 | 1,032 | **+3.20%** |");
  assert.equal(rows.length, ROWS);
  assert.match(out, /\*\*1 over the limit\*\*/);
});
