// The HTML renderer's instruction counts (crates/simplehtml/bench) as a
// Markdown table for a CI job's summary: what changed against main's counts,
// any over the limit first, then biggest change first, and the totals for
// each kind of benchmark.
//
//   node tools/bench-table.ts BENCH.jsonl
//
// BENCH.jsonl is gungraun's output with --output-format=json: a line of JSON
// for each benchmark. Its instructions are Callgrind's Ir, with main's (old)
// when it was compared with a baseline.
import { readFileSync } from "node:fs";

/** One benchmark's instructions, now and in main's baseline. */
export interface Count {
  name: string;
  kind: string;
  now: number;
  main?: number;
  /** Over the limit gungraun was given: the job fails. */
  regressed: boolean;
}

/** Changes smaller than this are left out of the table: noise, or nothing. */
export const SHOWN = 0.005;
/** At most this many rows of changes. */
export const ROWS = 50;

interface Metric {
  values?: { new?: number; old?: number };
}
interface Line {
  function_name?: string;
  id?: string;
  profiles?: { tool?: string; data?: { total?: { metrics?: Record<string, Metric>; regressions?: unknown[] } } }[];
}

/** Each benchmark's count from gungraun's JSON lines. */
export function parse(jsonl: string): Count[] {
  const out: Count[] = [];
  for (const text of jsonl.split("\n")) {
    if (!text.trim()) continue;
    const line = JSON.parse(text) as Line;
    const total = line.profiles?.find((p) => p.tool === "Callgrind")?.data?.total;
    const ir = total?.metrics?.Ir?.values;
    if (ir?.new === undefined) continue;
    out.push({
      name: line.id ?? "?",
      kind: line.function_name ?? "?",
      now: ir.new,
      main: ir.old,
      regressed: (total?.regressions?.length ?? 0) > 0,
    });
  }
  return out;
}

/** The change from main's count, as a fraction (0.03 is 3% more). */
export function change(c: Count): number | undefined {
  return c.main ? c.now / c.main - 1 : undefined;
}

const number = (n: number) => Math.round(n).toLocaleString("en-US");
const percent = (f: number) => `${f >= 0 ? "+" : "−"}${Math.abs(f * 100).toFixed(2)}%`;

/** The summary: a line of totals, the changes, and each kind's total. */
export function table(counts: Count[]): string {
  const compared = counts.filter((c) => c.main !== undefined);
  const regressed = counts.filter((c) => c.regressed);
  // Those over the limit first, so the table always shows what failed the
  // job, however much bigger other changes are; then the biggest changes.
  const changed = compared
    .filter((c) => c.regressed || Math.abs(change(c) ?? 0) >= SHOWN)
    .sort(
      (a, b) =>
        Number(b.regressed) - Number(a.regressed) || Math.abs(change(b) ?? 0) - Math.abs(change(a) ?? 0),
    );
  const lines = ["### HTML renderer instruction counts", ""];
  if (counts.length === 0) return [...lines, "No benchmarks ran.", ""].join("\n");
  const parts = [`${counts.length} benchmarks`];
  if (compared.length === 0) {
    parts.push("no counts from main to compare with: these are the new baseline");
  } else {
    if (regressed.length > 0) parts.push(`**${regressed.length} over the limit**`);
    parts.push(`${changed.length} changed by ${SHOWN * 100}% or more against main's`);
    if (compared.length < counts.length) parts.push(`${counts.length - compared.length} new`);
  }
  lines.push(parts.join(", ") + ".", "");
  if (changed.length > 0) {
    lines.push("| benchmark | main | now | change |", "|---|---:|---:|---:|");
    for (const c of changed.slice(0, ROWS)) {
      const f = percent(change(c) ?? 0);
      lines.push(`| ${c.kind} ${c.name} | ${number(c.main ?? 0)} | ${number(c.now)} | ${c.regressed ? `**${f}**` : f} |`);
    }
    if (changed.length > ROWS) lines.push("", `and ${changed.length - ROWS} more.`);
    lines.push("");
  }
  const kinds = [...new Set(counts.map((c) => c.kind))];
  lines.push("| all of a kind | benchmarks | main | now | change |", "|---|---:|---:|---:|---:|");
  for (const kind of kinds) {
    const of = counts.filter((c) => c.kind === kind);
    const now = of.reduce((s, c) => s + c.now, 0);
    const both = of.filter((c) => c.main !== undefined);
    const main = both.reduce((s, c) => s + (c.main ?? 0), 0);
    const nowBoth = both.reduce((s, c) => s + c.now, 0);
    const delta = main ? percent(nowBoth / main - 1) : "";
    lines.push(`| ${kind} | ${of.length} | ${main ? number(main) : ""} | ${number(now)} | ${delta} |`);
  }
  lines.push("");
  return lines.join("\n");
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const file = process.argv[2];
  if (!file) {
    console.error("usage: node tools/bench-table.ts BENCH.jsonl");
    process.exit(2);
  }
  let text = "";
  try {
    text = readFileSync(file, "utf8");
  } catch {
    // The benchmarks didn't get as far as writing it: say so in the summary.
  }
  process.stdout.write(table(parse(text)));
}
