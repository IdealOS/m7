// Which crate owns what, and which may depend on which: docs/system-map.md, and
// the check that the code still follows it (issue #1434).
//
//   node tools/system-map.ts            check the rules, and that the page is current
//   node tools/system-map.ts --write    write docs/system-map.md
//
// tools/system-map.json gives each workspace crate a kind, and the rules follow
// from the kinds:
//
//   contract  the messages every program speaks (protocol). Depends on no crate here.
//   library   code programs link. Depends on contracts and libraries only.
//   program   something that runs on the device: a service, the bus, the compositor,
//             the session, app-host. Depends on contracts and libraries only, never
//             on another program's crate: programs meet on the bus.
//   tool      a command-line tool, a benchmark or a probe. May depend on anything.
//
// And the document store (`db`) is linked only by the programs the file lists under
// "store": everyone else reads and writes documents through the `db` service, which
// is where permissions are checked.
//
// "exceptions" are dependencies that break a rule today. The list can only shrink:
// one that's no longer needed fails the check until it is taken out.
//
// It reads the Cargo.toml files themselves, so it needs no Rust toolchain.
import { readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export type Kind = "contract" | "library" | "program" | "tool";

export interface Crate {
  name: string;
  /** Its folder, from the repository's root. */
  path: string;
  description: string;
  /** The workspace crates it depends on, tests' dependencies left out. */
  uses: string[];
}

export interface Rules {
  kinds: Record<string, Kind>;
  /** The programs that may link the document store. */
  store: string[];
  /** "from -> to" dependencies allowed against the rules. */
  exceptions: string[];
}

/** A manifest's package name, description and dependencies' names (not tests'). */
export function manifest(toml: string): { name: string; description: string; deps: string[] } {
  let section = "";
  let name = "";
  let description = "";
  const deps = new Set<string>();
  const inDeps = (s: string) => /^(target\..*\.)?(build-)?dependencies$/.test(s);
  for (const raw of toml.split("\n")) {
    const line = raw.trim();
    const head = /^\[([^\]]+)\]/.exec(line);
    if (head) {
      section = head[1];
      // [dependencies.name], the long form of one dependency.
      const long = /^((?:target\..*\.)?(?:build-)?dependencies)\.([A-Za-z0-9_-]+)$/.exec(section);
      if (long) deps.add(long[2]);
      continue;
    }
    if (section === "package") {
      const field = /^(name|description)\s*=\s*"((?:[^"\\]|\\.)*)"/.exec(line);
      if (field?.[1] === "name") name = field[2];
      if (field?.[1] === "description") description = field[2].replace(/\\"/g, '"');
    } else if (inDeps(section)) {
      const dep = /^([A-Za-z0-9_-]+)\s*(=|\.)/.exec(line);
      if (dep) deps.add(/package\s*=\s*"([^"]+)"/.exec(line)?.[1] ?? dep[1]);
    }
  }
  return { name, description, deps: [...deps] };
}

/** The workspace's members' folders, from the root Cargo.toml. */
export function members(rootToml: string): string[] {
  const list = /^members\s*=\s*\[([^\]]*)\]/m.exec(rootToml)?.[1] ?? "";
  return [...list.matchAll(/"([^"]+)"/g)].map((m) => m[1]);
}

/** What breaks the rules, a line each; empty when all is well. */
export function problems(crates: Crate[], rules: Rules): string[] {
  const out: string[] = [];
  const names = new Set(crates.map((c) => c.name));
  for (const c of crates) if (!rules.kinds[c.name]) out.push(`${c.name} has no kind in tools/system-map.json: contract, library, program or tool.`);
  for (const name of Object.keys(rules.kinds)) if (!names.has(name)) out.push(`${name} is in tools/system-map.json and isn't a crate of the workspace any more: take it out.`);
  const allowed = new Set(rules.exceptions);
  const broken = new Set<string>();
  for (const c of crates) {
    const kind = rules.kinds[c.name];
    for (const dep of c.uses) {
      const on = rules.kinds[dep];
      if (!kind || !on) continue;
      let why = "";
      if (kind === "contract") why = "a contract depends on no other crate here";
      else if (kind === "library" && (on === "program" || on === "tool")) why = `a library can't depend on a ${on}`;
      else if (kind === "program" && on === "program") why = "programs meet on the bus, not by linking each other";
      else if (kind === "program" && on === "tool") why = "a program can't depend on a tool";
      else if (dep === "db" && kind === "program" && !rules.store.includes(c.name)) why = "only the programs under \"store\" link the document store; the rest go through the db service";
      if (!why) continue;
      const edge = `${c.name} -> ${dep}`;
      broken.add(edge);
      if (!allowed.has(edge)) out.push(`${edge}: ${why}.`);
    }
  }
  for (const edge of rules.exceptions) if (!broken.has(edge)) out.push(`The exception "${edge}" is no longer needed: take it out of tools/system-map.json.`);
  return out;
}

const KINDS: [Kind, string, string][] = [
  ["contract", "Contract", "The messages every program speaks. Depends on no other crate here."],
  ["library", "Libraries", "Code that programs link. A library depends on the contract and on other libraries only."],
  ["program", "Programs", "What runs on the device: the services, the bus, the compositor, the session and the app host. A program depends on the contract and on libraries, never on another program's crate. Programs meet on the bus."],
  ["tool", "Tools", "Command-line tools, benchmarks and probes. They may depend on anything."],
];

/** docs/system-map.md. */
export function page(crates: Crate[], rules: Rules): string {
  const lines = [
    "# System map",
    "",
    "Which crate owns what, and which may depend on which. This page is written by `node tools/system-map.ts --write` from each crate's `description` and from `tools/system-map.json`; CI fails if it is out of date or if a dependency breaks the rules below.",
    "",
    "## The rules",
    "",
    ...KINDS.map(([, title, rule]) => `- **${title}.** ${rule}`),
    `- **The document store.** Only ${rules.store.map((s) => `\`${s}\``).join(", ")} link \`db\`. Every other program reads and writes documents through the \`db\` service, where permissions are checked.`,
    "",
    "`crates/browser-host` (the web engine's host) builds on its own outside the workspace and isn't listed; it is a program.",
    "",
    "A new crate needs a kind in `tools/system-map.json`. A dependency that breaks a rule needs a line under `exceptions` there and a reason in the pull request; the list is meant to shrink.",
    "",
  ];
  if (rules.exceptions.length) {
    lines.push("Exceptions today:", "", ...rules.exceptions.map((e) => `- \`${e}\``), "");
  }
  for (const [kind, title] of KINDS) {
    const of = crates.filter((c) => rules.kinds[c.name] === kind).sort((a, b) => a.name.localeCompare(b.name));
    if (!of.length) continue;
    lines.push(`## ${title}`, "", "| crate | owns | depends on |", "|---|---|---|");
    for (const c of of) lines.push(`| [\`${c.name}\`](https://github.com/moxonhq/moxon-os/tree/main/${c.path}) | ${c.description.replace(/\|/g, "\\|")} | ${c.uses.map((u) => `\`${u}\``).join(", ")} |`);
    lines.push("");
  }
  return lines.join("\n");
}

/** The workspace's crates, read from the manifests under `repo`. */
export function workspace(repo: string): Crate[] {
  const read = members(readFileSync(join(repo, "Cargo.toml"), "utf8")).map((path) => ({ path, ...manifest(readFileSync(join(repo, path, "Cargo.toml"), "utf8")) }));
  const names = new Set(read.map((c) => c.name));
  return read.map((c) => ({ name: c.name, path: c.path, description: c.description, uses: c.deps.filter((d) => names.has(d) && d !== c.name).sort() }));
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const repo = resolve(fileURLToPath(import.meta.url), "../..");
  const rules = JSON.parse(readFileSync(join(repo, "tools/system-map.json"), "utf8")) as Rules;
  const crates = workspace(repo);
  const out = join(repo, "docs/system-map.md");
  if (process.argv.includes("--write")) {
    writeFileSync(out, page(crates, rules));
    console.log(`Wrote docs/system-map.md: ${crates.length} crates.`);
  }
  const found = problems(crates, rules);
  let current = "";
  try {
    current = readFileSync(out, "utf8");
  } catch {
    // Not written yet: out of date.
  }
  if (current !== page(crates, rules)) found.push("docs/system-map.md is out of date: run node tools/system-map.ts --write.");
  for (const p of found) console.log(`::error file=tools/system-map.json::${p}`);
  if (found.length) process.exit(1);
  console.log(`${crates.length} crates follow the dependency rules (${rules.exceptions.length} exceptions).`);
}
