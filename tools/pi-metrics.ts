// Turn what tools/pi-nightly saved from the Pi into numbers for tools/metrics.ts:
// one KEY=VALUE per line on stdout.
//
//   node tools/pi-metrics.ts DIR
//
// DIR holds any of:
//   drag-bench.md  tools/pi-bench drag-bench's report: frame and GPU times, median
//                  and 99th percentile, for moving and resizing a window. With several
//                  runs, each number is the median over the runs.
//   html-bench.md  tools/pi-html-bench's report: the largest page's normalize, parse,
//                  cold layout and draw times, peak memory, each stress page's
//                  scrolling frame, GPU and 90th percentile frame times, and each
//                  quad shader's threads and instructions (tools/shader-stats.ts).
//   servo-bench.md tools/pi-servo-bench's report: the local article's first frame,
//                  load, scrolling and memory (the live sites change daily, so not them).
//   memory.txt     /proc/meminfo, a line "---", then "NAME RSS_KIB CMDLINE" for each
//                  process: memory in use, and each service's and app's resident set.
//
// A report that's missing or that doesn't parse adds nothing; the others still count.

import { existsSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { fromReport } from "./shader-stats.ts";

export type Metrics = Record<string, number>;

const median = (xs: number[]): number => {
  const s = [...xs].sort((a, b) => a - b);
  const m = s.length >> 1;
  return s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2;
};
const round = (x: number, places = 2): number => Math.round(x * 10 ** places) / 10 ** places;

/**
 * drag-bench rows: "move 240 … gpu_med gpu_p99 frame_med frame_p99 max redrew% full shade".
 * The columns before them have grown over time, so read from the end.
 */
export function dragBench(text: string): Metrics {
  const rows = new Map<string, { frame: number[]; frameP99: number[]; gpu: number[]; gpuP99: number[]; redrew: number[] }>();
  for (const line of text.split("\n")) {
    const t = line.trim().split(/\s+/);
    if (!/^(move|resize|animate|open|close|minimize|restore|genie-minimize|genie-restore)$/.test(t[0] ?? "") || !/^\d+$/.test(t[1] ?? "") || t.length < 10) continue;
    const at = (i: number) => Number(t[t.length + i]);
    const redrew = t[t.length - 3];
    if (!redrew.endsWith("%")) continue;
    const r = rows.get(t[0]) ?? { frame: [], frameP99: [], gpu: [], gpuP99: [], redrew: [] };
    r.frame.push(at(-6));
    r.frameP99.push(at(-5));
    r.gpu.push(at(-8));
    r.gpuP99.push(at(-7));
    r.redrew.push(Number(redrew.slice(0, -1)));
    rows.set(t[0], r);
  }
  const m: Metrics = {};
  for (const [name, r] of rows) {
    if ([...r.frame, ...r.frameP99, ...r.gpu, ...r.gpuP99].some((v) => !Number.isFinite(v))) continue;
    m[`pi.drag.${name}.frame_ms`] = round(median(r.frame));
    m[`pi.drag.${name}.frame_p99_ms`] = round(median(r.frameP99));
    m[`pi.drag.${name}.gpu_ms`] = round(median(r.gpu));
    m[`pi.drag.${name}.gpu_p99_ms`] = round(median(r.gpuP99));
  }
  return m;
}

/** html-bench's first Markdown table (the timings; the tables after it count
 * work): the page with the most HTML, and peak memory. */
export function htmlBench(text: string): Metrics {
  const m: Metrics = {};
  const all = text.split("\n");
  const start = all.findIndex((l) => l.startsWith("|"));
  const end = start < 0 ? -1 : all.findIndex((l, i) => i > start && !l.startsWith("|"));
  const lines = start < 0 ? [] : all.slice(start, end < 0 ? undefined : end);
  if (lines.length >= 3) {
    const head = lines[0].split("|").slice(1, -1).map((c) => c.trim());
    const col = (name: string) => head.indexOf(name);
    const rows = lines.slice(2).map((l) => l.split("|").slice(1, -1).map((c) => c.trim()));
    const kb = col("HTML KB");
    const biggest = rows.reduce<string[] | undefined>((best, r) => (best === undefined || Number(r[kb]) > Number(best[kb]) ? r : best), undefined);
    if (biggest) {
      for (const [name, key] of [
        ["normalize", "normalize_ms"],
        ["parse+check", "parse_ms"],
        ["layout cold", "layout_cold_ms"],
        ["layout warm", "layout_warm_ms"],
        ["draw", "draw_ms"],
      ]) {
        const v = Number(biggest[col(name)]);
        if (col(name) >= 0 && Number.isFinite(v)) m[`pi.html.big_page.${key}`] = v;
      }
    }
    const cold = col("layout cold");
    if (cold >= 0) {
      const all = rows.map((r) => Number(r[cold])).filter(Number.isFinite);
      if (all.length) m["pi.html.layout_cold_median_ms"] = round(median(all));
    }
  }
  // The stress pages, scrolled: their own table.
  const stress = all.findIndex((l) => l.startsWith("| stress page |"));
  if (stress >= 0) {
    const head = all[stress].split("|").slice(1, -1).map((c) => c.trim());
    for (const l of all.slice(stress + 2)) {
      if (!l.startsWith("|")) break;
      const r = l.split("|").slice(1, -1).map((c) => c.trim());
      for (const [name, key] of [
        ["frame", "frame_ms"],
        ["gpu", "gpu_ms"],
        ["p90", "frame_p90_ms"],
      ]) {
        const v = Number(r[head.indexOf(name)]);
        if (head.includes(name) && /^[a-z0-9_-]+$/.test(r[0]) && Number.isFinite(v)) m[`pi.html.stress.${r[0]}.${key}`] = v;
      }
    }
  }
  const peak = /peak memory:\s*([\d.]+)\s*MB/.exec(text);
  if (peak) m["pi.html.peak_memory_mb"] = Number(peak[1]);
  return m;
}

/** What a process is called in the numbers: an app by its id's last part, else its name. */
export function processName(comm: string, cmdline: string): string {
  const app = /--app\s+(\S+)/.exec(cmdline);
  if (comm === "app-host" && app) return `app.${app[1].split(".").pop()}`;
  return comm.replace(/[^A-Za-z0-9_-]/g, "_");
}

/** /proc/meminfo, then "---", then "NAME RSS_KIB CMDLINE…" per process. */
export function memory(text: string): Metrics {
  const [info, procs = ""] = text.split(/^---$/m);
  const m: Metrics = {};
  const kib = (name: string) => {
    const r = new RegExp(`^${name}:\\s+(\\d+) kB`, "m").exec(info);
    return r ? Number(r[1]) : undefined;
  };
  const total = kib("MemTotal"), available = kib("MemAvailable");
  if (total !== undefined && available !== undefined) {
    m["pi.mem.used_kib"] = total - available;
    m["pi.mem.available_kib"] = available;
  }
  const rss = new Map<string, number>();
  let apps = 0;
  for (const line of procs.split("\n")) {
    const match = /^(\S+)\s+(\d+)\s*(.*)$/.exec(line.trim());
    if (!match) continue;
    const name = processName(match[1], match[3]);
    rss.set(name, (rss.get(name) ?? 0) + Number(match[2]));
    if (name.startsWith("app.")) apps += Number(match[2]);
  }
  // Ours only: the services session runs, the compositor and the apps. Kernel
  // threads have no resident set and so never show up.
  const ours = /^(app\..+|session|compositor|busd|dbd|permd|secretsd|passwordsd|ptyd|netd|btd|sysmond|backupd|importd|import-reader|pdfd|pdf-worker|printd|page-worker|videod|audiod|maild|html-worker|jellyfind|feedd|feed-worker|weatherd|weblited|weblite-worker|speechd|modeld|ocr-worker|sherpa-onnx-offline|synthd|schedd|remoted|remote-helper|computersd|sociald|net-fetch|devd|browser-host)$/;
  let sum = 0;
  for (const [name, v] of rss) {
    if (!ours.test(name)) continue;
    m[`pi.rss.${name}_kib`] = v;
    sum += v;
  }
  if (sum > 0) m["pi.rss.total_kib"] = sum;
  if (apps > 0) m["pi.rss.apps_kib"] = apps;
  return m;
}

/** What a `BENCH {json}` line says, by the names it uses there. */
const BENCH_KEYS = [
  "first_frame_ms",
  "load_ms",
  "wheel_to_frame_p50_ms",
  "scroll_paint_p50_ms",
  "rss_mb",
  "threads",
] as const;

/**
 * servo-bench: the local article's `BENCH {json}` line (the one page that's the
 * same every run), and its resident memory once closed and trimmed, from the
 * "- then trimmed: RSS N MB" line after it.
 */
export function servoBench(text: string): Metrics {
  const m: Metrics = {};
  const lines = text.split("\n");
  const at = lines.findIndex((l) => l.startsWith("BENCH ") && l.includes("/servo-bench/article.html"));
  if (at < 0) return m;
  let bench: Record<string, unknown>;
  try {
    bench = JSON.parse(lines[at].slice("BENCH ".length));
  } catch {
    return m;
  }
  for (const key of BENCH_KEYS) {
    const v = bench[key];
    if (typeof v === "number" && Number.isFinite(v)) m[`pi.servo.article.${key}`] = round(v, 1);
  }
  for (const l of lines.slice(at + 1)) {
    if (l.startsWith("BENCH ")) break;
    const closed = /^- then trimmed: RSS (\d+) MB/.exec(l);
    if (closed) {
      m["pi.servo.article.closed_rss_mb"] = Number(closed[1]);
      break;
    }
  }
  return m;
}

/** Each quad shader's threads and instructions on the GPU, from html-bench's
 * report (tools/shader-stats.ts). */
export function quadShaders(text: string): Metrics {
  const m: Metrics = {};
  for (const s of fromReport(text)) {
    m[`pi.shader.${s.name}.threads`] = s.threads;
    m[`pi.shader.${s.name}.instructions`] = s.instructions;
  }
  return m;
}

export function collect(dir: string): Metrics {
  const read = (f: string) => (existsSync(join(dir, f)) ? readFileSync(join(dir, f), "utf8") : "");
  return {
    ...dragBench(read("drag-bench.md")),
    ...htmlBench(read("html-bench.md")),
    ...quadShaders(read("html-bench.md")),
    ...servoBench(read("servo-bench.md")),
    ...memory(read("memory.txt")),
  };
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const dir = process.argv[2];
  if (!dir) {
    console.error("usage: node tools/pi-metrics.ts DIR");
    process.exit(2);
  }
  for (const [k, v] of Object.entries(collect(dir))) console.log(`${k}=${v}`);
}
