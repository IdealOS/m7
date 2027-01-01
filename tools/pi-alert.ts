// Which of tonight's Pi numbers moved more than 10% from their median over the
// last 7 nights: a Markdown report for an issue, or nothing when none did.
//
//   node tools/pi-alert.ts METRICS.txt [HISTORY.jsonl]
//
// METRICS.txt is tools/pi-metrics.ts's output (KEY=VALUE a line), not yet
// recorded. HISTORY.jsonl is the project's metrics (tools/metrics.ts), by
// default metrics.jsonl on origin's metrics branch; its `pi` records are the
// nights before. tools/pi-nightly writes the report to target/pi-nightly/moved.md
// and .github/workflows/pi-nightly.yml files it as a `pi-nightly` issue.
//
// Until there are 7 nights to compare with, nothing is reported: a median of
// fewer would move with every night. A quad shader's threads on the GPU
// (pi.shader.NAME.threads, see tools/shader-stats.ts) are compared with the
// night before alone, and any fewer are reported: 2 threads, not 4, slows every
// pixel the shader draws, and it's a change, not noise.
//
// Two kinds of number would report noise: those that follow how the Pi was used and
// what mail came in (pi.used.*, and the newest emails' time and bytes) are recorded
// but never reported, and the rare worst cases of waits (their p90, p99 and worst)
// only past 50%.
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

import type { Metrics, MetricsRecord } from "./metrics.ts";

export const NIGHTS = 7;
export const LIMIT = 0.1;

export interface Moved {
  key: string;
  tonight: number;
  median: number;
  /** tonight / median - 1: 0.12 is 12% more. */
  change: number;
}

const median = (xs: number[]): number => {
  const s = [...xs].sort((a, b) => a - b);
  const m = s.length >> 1;
  return s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2;
};

/** KEY=VALUE lines, as tools/pi-metrics.ts prints them. */
export function parseMetrics(text: string): Metrics {
  const m: Metrics = {};
  for (const line of text.split("\n")) {
    const at = line.indexOf("=");
    const v = Number(line.slice(at + 1));
    if (at > 0 && Number.isFinite(v)) m[line.slice(0, at).trim()] = v;
  }
  return m;
}

/** The Pi's nights, oldest first, from the metrics history. */
export function nights(jsonl: string): Metrics[] {
  const records: MetricsRecord[] = [];
  for (const line of jsonl.split("\n")) {
    if (!line.trim()) continue;
    try {
      const r = JSON.parse(line) as MetricsRecord;
      if (r.source === "pi" && r.metrics) records.push(r);
    } catch {
      // A line that doesn't parse is skipped, as the chart page does.
    }
  }
  records.sort((a, b) => a.recorded.localeCompare(b.recorded));
  return records.map((r) => r.metrics);
}

/** Numbers that change with the person's day rather than the code. */
const FOLLOWS_USE = /^pi\.used\.|^pi\.db\.newest50_/;
/** The slowest few of a wait, which one hiccup moves. */
const RARE = /^pi\.(input|scroll|store|db|bus)\..*_(p90|p99|worst)_ms$/;
const RARE_LIMIT = 0.5;

const THREADS = /^pi\.shader\.\w+\.threads$/;

/** The stress tests (tools/pi-latency's stress part) have pass marks, not medians:
 * near zero, a number's move from night to night is all noise, and a desktop that
 * froze under load moves it a hundredfold. */
const STRESS = /^pi\.stress\./;
/** The pointer's worst delay under any of the loads, in ms. */
export const STRESS_INPUT_MS = 250;
/** The share of refreshes a drag may miss under any of the loads. */
export const STRESS_MISSED_PCT = 25;

/** The longest save in store-bench (`pi.store.*_worst_ms`) has a pass mark too:
 * it is one save in thousands, so it swings from night to night (84 to 1,002 ms
 * over four runs, one commit waiting on the SD card), and what matters is that
 * none stalls for seconds as they did before #1458 (3 to 5 s). */
const STORE_WORST = /^pi\.store\.\w+_worst_ms$/;
/** The longest a save may take, in ms. */
export const STORE_SAVE_MS = 2000;

/** The numbers over their pass marks tonight, however few nights there are
 * ("median" is the mark). */
export function overMarks(tonight: Metrics): Moved[] {
  const out: Moved[] = [];
  for (const [key, value] of Object.entries(tonight)) {
    const mark = /^pi\.stress\.\w+\.input_p99_ms$/.test(key)
      ? STRESS_INPUT_MS
      : /^pi\.stress\.\w+\.missed_pct$/.test(key)
        ? STRESS_MISSED_PCT
        : STORE_WORST.test(key)
          ? STORE_SAVE_MS
          : undefined;
    if (mark !== undefined && value > mark) out.push({ key, tonight: value, median: mark, change: value / mark - 1 });
  }
  return out.sort((a, b) => b.change - a.change);
}

/** Tonight's numbers more than `limit` from their median over the last `count`
 * nights that have them, biggest move first. Shaders' threads are fewerThreads()'. */
export function moved(tonight: Metrics, before: Metrics[], limit = LIMIT, count = NIGHTS): Moved[] {
  const out: Moved[] = [];
  for (const [key, value] of Object.entries(tonight)) {
    if (THREADS.test(key) || FOLLOWS_USE.test(key) || STRESS.test(key) || STORE_WORST.test(key)) continue;
    const past = before.map((m) => m[key]).filter((v): v is number => Number.isFinite(v));
    if (past.length < count) continue;
    const mid = median(past.slice(-count));
    if (mid === 0) continue;
    const change = value / mid - 1;
    if (Math.abs(change) > (RARE.test(key) ? Math.max(limit, RARE_LIMIT) : limit)) out.push({ key, tonight: value, median: mid, change });
  }
  return out.sort((a, b) => Math.abs(b.change) - Math.abs(a.change));
}

/** The quad shaders on fewer threads tonight than on the last night that had
 * them ("median" is that night's). */
export function fewerThreads(tonight: Metrics, before: Metrics[]): Moved[] {
  const out: Moved[] = [];
  for (const [key, value] of Object.entries(tonight)) {
    if (!THREADS.test(key)) continue;
    const last = before.map((m) => m[key]).filter((v): v is number => Number.isFinite(v)).at(-1);
    if (last !== undefined && value < last) out.push({ key, tonight: value, median: last, change: value / last - 1 });
  }
  return out;
}

/** The report: a table of what moved, and of shaders on fewer threads, or ""
 * when nothing did. */
export function report(list: Moved[], runUrl = "", threads: Moved[] = [], stress: Moved[] = []): string {
  const failed = stress.length
    ? [
        stress.every((m) => STRESS.test(m.key))
          ? `${stress.length} of the stress tests' numbers are over their pass marks${runUrl ? ` (${runUrl})` : ""}: the desktop didn't stay responsive under that load (latency.txt's "Stress" part; tools/pi-latency HOST stress runs it again).`
          : `${stress.length} of the numbers with pass marks are over them${runUrl ? ` (${runUrl})` : ""}. A \`pi.store\` one is a save that stalled (latency.txt's store table and its "Slowest" lines say where the time went); a \`pi.stress\` one is the desktop not staying responsive under that load (latency.txt's "Stress" part).`,
        "",
        "| number | tonight | pass mark |",
        "|---|---:|---:|",
        ...stress.map((m) => `| \`${m.key}\` | ${Math.round(m.tonight * 10) / 10} | ${m.median} |`),
        "",
      ]
    : [];
  const lines = threads.length
    ? [
        `${threads.length} of the quad shaders run on fewer threads on the Pi's GPU than the night before${runUrl ? ` (${runUrl})` : ""}: each pixel they draw is slower. html-bench.md's "Quad shaders on the GPU" has them all; a shader needing more registers than about 40 drops from 4 threads to 2 (#1073).`,
        "",
        "| shader | tonight | the night before |",
        "|---|---:|---:|",
        ...threads.map((m) => `| \`${m.key.split(".")[2]}\` | ${m.tonight} | ${m.median} |`),
        "",
      ]
    : [];
  lines.unshift(...failed);
  if (list.length === 0) return lines.join("\n");
  const n = (v: number) => (Math.abs(v) >= 100 ? Math.round(v).toLocaleString("en-US") : String(Math.round(v * 100) / 100));
  lines.push(
    `${list.length} of the Pi's numbers moved more than ${LIMIT * 100}% from their median over the last ${NIGHTS} nights${runUrl ? ` (${runUrl})` : ""}.`,
    "",
    "| number | tonight | median | change |",
    "|---|---:|---:|---:|",
    ...list.map((m) => `| \`${m.key}\` | ${n(m.tonight)} | ${n(m.median)} | ${m.change >= 0 ? "+" : "−"}${Math.abs(m.change * 100).toFixed(1)}% |`),
    "",
    `Times are milliseconds and memory KiB unless the name says otherwise; a wait's p90, p99 and worst count from ${RARE_LIMIT * 100}%. The history is charted at https://moxonhq.github.io/moxon-os/metrics/.`,
    "",
  );
  return lines.join("\n");
}

function history(): string {
  const run = (args: string[]) => execFileSync("git", args, { encoding: "utf8", maxBuffer: 1 << 28 });
  run(["fetch", "-q", "origin", "metrics"]);
  return run(["show", "FETCH_HEAD:metrics.jsonl"]);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [file, historyFile] = process.argv.slice(2);
  if (!file) {
    console.error("usage: node tools/pi-alert.ts METRICS.txt [HISTORY.jsonl]");
    process.exit(2);
  }
  const runUrl = process.env.GITHUB_RUN_ID
    ? `${process.env.GITHUB_SERVER_URL}/${process.env.GITHUB_REPOSITORY}/actions/runs/${process.env.GITHUB_RUN_ID}`
    : "";
  const past = nights(historyFile ? readFileSync(historyFile, "utf8") : history());
  const tonight = parseMetrics(readFileSync(file, "utf8"));
  process.stdout.write(report(moved(tonight, past), runUrl, fewerThreads(tonight, past), overMarks(tonight)));
}
