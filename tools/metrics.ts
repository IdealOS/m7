// Numbers about the project, kept over time: lines of code, tests, crates, apps,
// dependencies, app bundle and binary sizes, and whatever a device run reports.
//
//   node tools/metrics.ts collect [--rev REV] [--source NAME] [--bundles] [--bins DIR [--bin-names "a b"]] [KEY=VALUE...]
//   node tools/metrics.ts backfill [--since DATE] [--until REV] [--out FILE]
//   node tools/metrics.ts push FILE...
//   node tools/metrics.ts record --source NAME [--rev REV] KEY=VALUE...
//
// collect prints one record, a line of JSON, for REV (default HEAD). The source
// numbers come from REV's tree in git, so nothing is checked out or built, and an
// old commit measures the same today as it did then. --bundles adds the size of
// each built app (apps/*/dist/sources.json, from `node tools/build-app.ts apps/*/`;
// apps/*/dist/app.js, the esbuild bundle, for commits from before apps ran from their sources),
// --bins DIR the size of each program in DIR (target/release; --bin-names keeps
// only those named), and KEY=VALUE any other number.
//
// backfill prints a record for each commit on main's first-parent line (from the
// start, or --since a date), skipping the screenshot commits CI makes.
//
// push appends records (files of JSON lines) to metrics.jsonl on the `metrics`
// branch and pushes it, retrying if someone else pushed first. CI runs it on every
// merge to main and nightly (.github/workflows/metrics.yml); the history is public at
// https://raw.githubusercontent.com/moxonhq/moxon-os/metrics/metrics.jsonl, and
// docs/metrics/ (https://moxonhq.github.io/moxon-os/metrics/) charts it.
//
// record is collect then push with just the numbers given: for numbers only a device
// can measure, such as a Pi's frame times or a built image's size, as in
//   node tools/metrics.ts record --source pi frame.p99_ms=12.4 rss.compositor_kib=81234
//
// A record is
//   {"schema":1,"sha":"…","date":"<commit time>","recorded":"<now>","source":"ci",
//    "subject":"<commit subject>","metrics":{"loc.rust":123, …}}
// with flat metric names: a new number is a new name, and charts skip names a
// record lacks.

import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync, appendFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), "..");
export const BRANCH = "metrics";
export const FILE = "metrics.jsonl";
export const SCHEMA = 1;

export type Metrics = Record<string, number>;

export interface MetricsRecord {
  schema: number;
  sha: string;
  date: string;
  recorded: string;
  source: string;
  subject: string;
  metrics: Metrics;
}

/** Paths whose files aren't the project's own code or prose. */
const EXCLUDE = [/^third_party\//, /^docs\/screenshots\//, /(^|\/)dist\//, /(^|\/)node_modules\//, /\.lock$/, /pnpm-lock\.yaml$/];

/** Which language a path counts as, or undefined when it's not counted. */
export function language(path: string, head: string): string | undefined {
  if (EXCLUDE.some((re) => re.test(path))) return undefined;
  const base = path.slice(path.lastIndexOf("/") + 1);
  const dot = base.lastIndexOf(".");
  const ext = dot > 0 ? base.slice(dot + 1) : "";
  switch (ext) {
    case "rs":
      return "rust";
    case "ts":
    case "tsx":
    case "js":
    case "mjs":
      return "typescript";
    case "wgsl":
      return "wgsl";
    case "sh":
      return "shell";
    case "css":
      return "css";
    case "html":
      return "html";
    case "md":
      return "docs";
    case "":
      return /^#!.*\b(sh|bash)\b/.test(head) ? "shell" : undefined;
    default:
      return undefined;
  }
}

/** The languages that count as code in loc.total (docs is prose). */
export const CODE = ["rust", "typescript", "wgsl", "shell", "css", "html"];

/** Non-blank lines. */
export function countLines(text: string): number {
  let n = 0;
  for (const line of text.split("\n")) if (line.trim() !== "") n++;
  return n;
}

/** Test functions: Rust's #[test] and #[tokio::test]-style attributes, and TS test()/it() calls. */
export function countTests(path: string, text: string): number {
  if (path.endsWith(".rs")) return (text.match(/^\s*#\[(?:[a-z_]+::)?test\]/gm) ?? []).length;
  if (/\.test\.tsx?$/.test(path)) return (text.match(/^\s*(?:test|it)\(/gm) ?? []).length;
  return 0;
}

function git(args: string[], input?: string): string {
  return execFileSync("git", args, { cwd: REPO, encoding: "utf8", input, maxBuffer: 1 << 30 });
}

/** Reads blobs by id, each once, however many commits share it. */
class Blobs {
  private cache = new Map<string, string>();
  read(ids: string[]): void {
    const missing = [...new Set(ids)].filter((id) => !this.cache.has(id));
    if (missing.length === 0) return;
    const out = execFileSync("git", ["cat-file", "--batch"], { cwd: REPO, input: missing.join("\n") + "\n", maxBuffer: 1 << 30 });
    let at = 0;
    for (const id of missing) {
      const nl = out.indexOf(10, at);
      const header = out.subarray(at, nl).toString();
      const size = Number(header.split(" ")[2]);
      this.cache.set(id, out.subarray(nl + 1, nl + 1 + size).toString("utf8"));
      at = nl + 1 + size + 1;
    }
  }
  get(id: string): string {
    return this.cache.get(id) ?? "";
  }
}

const blobs = new Blobs();

interface Entry {
  id: string;
  size: number;
  path: string;
}

function tree(rev: string): Entry[] {
  return git(["ls-tree", "-r", "-z", "--long", rev])
    .split("\0")
    .filter((l) => l !== "")
    .flatMap((l) => {
      const tab = l.indexOf("\t");
      const [, type, id, size] = l.slice(0, tab).split(/\s+/);
      return type === "blob" ? [{ id, size: Number(size), path: l.slice(tab + 1) }] : [];
    });
}

/** The numbers that come from REV's files alone. */
export function sourceMetrics(rev: string): Metrics {
  const entries = tree(rev);
  const wanted = entries.filter((e) => e.size < 2_000_000 && !EXCLUDE.some((re) => re.test(e.path)));
  blobs.read(wanted.map((e) => e.id));
  const m: Metrics = {};
  const add = (k: string, v: number) => (m[k] = (m[k] ?? 0) + v);
  let tracked = 0;
  for (const e of entries) tracked += e.size;
  for (const e of wanted) {
    const text = blobs.get(e.id);
    const lang = language(e.path, text.slice(0, 80));
    if (lang === undefined) continue;
    const lines = countLines(text);
    add(`loc.${lang}`, lines);
    add(`files.${lang}`, 1);
    if (CODE.includes(lang)) {
      add("loc.total", lines);
      add("files.code", 1);
    }
    const tests = countTests(e.path, text);
    if (tests > 0) add(e.path.endsWith(".rs") ? "tests.rust" : "tests.typescript", tests);
  }
  m["tests.total"] = (m["tests.rust"] ?? 0) + (m["tests.typescript"] ?? 0);
  m["crates"] = entries.filter((e) => /^crates\/[^/]+\/Cargo\.toml$/.test(e.path)).length;
  m["apps"] = entries.filter((e) => /^apps\/[^/]+\/package\.json$/.test(e.path)).length;
  m["services"] = entries.filter((e) => /^crates\/[^/]+d\/Cargo\.toml$/.test(e.path)).length;
  const lock = entries.find((e) => e.path === "Cargo.lock");
  if (lock) {
    blobs.read([lock.id]);
    m["deps.cargo"] = (blobs.get(lock.id).match(/^\[\[package\]\]$/gm) ?? []).length;
  }
  m["repo.tracked_bytes"] = tracked;
  m["repo.commits"] = Number(git(["rev-list", "--count", rev]).trim());
  return m;
}

/** The size of each app's built code: apps/<name>/dist/sources.json (or
 * app.wasm), or the bundle (dist/app.js) older commits built. */
export function bundleMetrics(appsDir = join(REPO, "apps")): Metrics {
  const m: Metrics = {};
  let total = 0;
  for (const name of readdirSync(appsDir).sort()) {
    const f = ["sources.json", "app.wasm", "app.js"].map((file) => join(appsDir, name, "dist", file)).find((p) => existsSync(p));
    if (f === undefined) continue;
    const size = statSync(f).size;
    m[`bundle.${name}_bytes`] = size;
    total += size;
  }
  if (total > 0) m["bundle.total_bytes"] = total;
  return m;
}

/** The size of each program (executable file) in DIR, such as target/release. */
export function binMetrics(dir: string, only?: string[]): Metrics {
  const m: Metrics = {};
  let total = 0;
  for (const name of readdirSync(dir).sort()) {
    const f = join(dir, name);
    const st = statSync(f);
    if (!st.isFile() || (st.mode & 0o111) === 0 || name.includes(".")) continue;
    if (only && !only.includes(name)) continue;
    m[`bin.${name}_bytes`] = st.size;
    total += st.size;
  }
  if (total > 0) m["bin.total_bytes"] = total;
  return m;
}

/** KEY=VALUE arguments as numbers. */
export function parsePairs(pairs: string[]): Metrics {
  const m: Metrics = {};
  for (const p of pairs) {
    const match = /^([A-Za-z0-9_.-]+)=(-?[0-9.]+(?:e-?[0-9]+)?)$/.exec(p);
    if (!match || !Number.isFinite(Number(match[2]))) throw new Error(`not KEY=NUMBER: ${p}`);
    m[match[1]] = Number(match[2]);
  }
  return m;
}

function commitInfo(rev: string): { sha: string; date: string; subject: string } {
  const [sha, date, ...subject] = git(["log", "-1", "--format=%H%n%cI%n%s", rev]).trimEnd().split("\n");
  return { sha, date, subject: subject.join(" ") };
}

export function makeRecord(rev: string, source: string, metrics: Metrics, now = new Date()): MetricsRecord {
  return { schema: SCHEMA, ...commitInfo(rev), recorded: now.toISOString(), source, metrics } as MetricsRecord;
}

/** Appends records to metrics.jsonl on the metrics branch, and pushes it. */
export function push(lines: string[], attempts = 5): void {
  for (const l of lines) JSON.parse(l); // each must be a record
  const dir = mkdtempSync(join(tmpdir(), "metrics-"));
  try {
    for (let attempt = 1; ; attempt++) {
      rmSync(dir, { recursive: true, force: true });
      const fetched = spawnSync("git", ["fetch", "-q", "origin", `refs/heads/${BRANCH}`], { cwd: REPO, stdio: "inherit" }).status === 0;
      if (fetched) git(["worktree", "add", "-q", "--detach", dir, "FETCH_HEAD"]);
      else {
        // The first record: the branch holds only the data, no code.
        git(["worktree", "add", "-q", "--detach", dir]);
        execFileSync("git", ["checkout", "-q", "--orphan", `${BRANCH}-new`], { cwd: dir });
        execFileSync("git", ["rm", "-rfq", "."], { cwd: dir });
      }
      try {
        appendFileSync(join(dir, FILE), lines.map((l) => l.trim() + "\n").join(""));
        execFileSync("git", ["add", FILE], { cwd: dir });
        execFileSync(
          "git",
          ["-c", "user.name=github-actions[bot]", "-c", "user.email=41898282+github-actions[bot]@users.noreply.github.com", "commit", "-qm", `Metrics: ${lines.length} record${lines.length === 1 ? "" : "s"}`],
          { cwd: dir },
        );
        if (spawnSync("git", ["push", "-q", "origin", `HEAD:refs/heads/${BRANCH}`], { cwd: dir, stdio: "inherit" }).status === 0) return;
      } finally {
        git(["worktree", "remove", "--force", dir]);
      }
      if (attempt >= attempts) throw new Error(`couldn't push to ${BRANCH} after ${attempts} tries`);
      console.error(`push to ${BRANCH} refused; fetching and trying again (${attempt}/${attempts})`);
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

function backfill(since: string | undefined, until: string): string[] {
  const args = ["log", "--first-parent", "--reverse", "--format=%H%x09%an", until];
  if (since) args.splice(1, 0, `--since=${since}`);
  const out: string[] = [];
  for (const line of git(args).trim().split("\n")) {
    const [sha, author] = line.split("\t");
    if (author === "github-actions[bot]") continue; // screenshot commits change no code
    const rec = makeRecord(sha, "backfill", sourceMetrics(sha));
    out.push(JSON.stringify(rec));
    console.error(`${sha.slice(0, 7)} ${rec.date.slice(0, 10)} loc ${rec.metrics["loc.total"]}`);
  }
  return out;
}

function main(argv: string[]): void {
  const [cmd, ...rest] = argv;
  const opts: Record<string, string> = {};
  const flags = new Set<string>();
  const pairs: string[] = [];
  const files: string[] = [];
  for (let i = 0; i < rest.length; i++) {
    const a = rest[i];
    if (a === "--bundles") flags.add(a);
    else if (a.startsWith("--")) opts[a.slice(2)] = rest[++i] ?? "";
    else if (a.includes("=")) pairs.push(a);
    else files.push(a);
  }
  const rev = opts.rev ?? "HEAD";
  switch (cmd) {
    case "collect": {
      const metrics: Metrics = { ...sourceMetrics(rev) };
      if (flags.has("--bundles")) Object.assign(metrics, bundleMetrics());
      if (opts.bins) Object.assign(metrics, binMetrics(opts.bins, opts["bin-names"]?.split(/\s+/).filter((n) => n !== "")));
      Object.assign(metrics, parsePairs(pairs));
      console.log(JSON.stringify(makeRecord(rev, opts.source ?? "local", metrics)));
      return;
    }
    case "backfill": {
      const lines = backfill(opts.since, opts.until ?? "origin/main");
      const text = lines.map((l) => l + "\n").join("");
      if (opts.out) writeFileSync(opts.out, text);
      else process.stdout.write(text);
      return;
    }
    case "push":
      if (files.length === 0) throw new Error("push: name files of records");
      push(files.flatMap((f) => readFileSync(f, "utf8").split("\n").filter((l) => l.trim() !== "")));
      return;
    case "record": {
      if (!opts.source) throw new Error("record: --source NAME (such as pi)");
      const metrics = parsePairs(pairs);
      if (Object.keys(metrics).length === 0) throw new Error("record: give KEY=VALUE numbers");
      push([JSON.stringify(makeRecord(rev, opts.source, metrics))]);
      return;
    }
    default:
      console.error("usage: node tools/metrics.ts collect|backfill|push|record …  (see the top of tools/metrics.ts)");
      process.exit(2);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main(process.argv.slice(2));
  } catch (e) {
    console.error(`metrics: ${(e as Error).message}`);
    process.exit(1);
  }
}
