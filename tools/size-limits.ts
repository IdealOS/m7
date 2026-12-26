// Files and functions that have grown too long to hold in mind: a warning in CI for
// each one over the limit that isn't on the list of those already there
// (tools/size-limits.json), and for each one on the list that has grown since.
//
//   node tools/size-limits.ts             check, printing GitHub warnings
//   node tools/size-limits.ts --update    write today's sizes to the list
//
// It only warns, and always exits 0 (issue #1434): the point for now is that
// long code stops growing without anyone noticing. The list can only shrink: an
// entry is a size allowed, and `--update` lowers entries and drops those now under
// the limit, but never raises one or adds one unless --add is given too.
//
// Rust under crates/ and TypeScript under sdk/src, apps/ and tools/. A function's
// length is from its `fn` (or `function`) line to its closing brace, counted by
// braces outside strings and comments: close enough for a limit this loose.
import { readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

/** Lines in a file. */
export const FILE_LINES = 2000;
/** Lines in a function. */
export const FUNCTION_LINES = 200;

export interface Long {
  /** `path` for a file, `path::name` for a function. */
  key: string;
  lines: number;
}

/** `text` with strings, character literals and comments blanked, line breaks kept. */
export function code(text: string): string {
  let out = "";
  let i = 0;
  const blank = (to: number) => {
    for (; i < to && i < text.length; i++) out += text[i] === "\n" ? "\n" : " ";
  };
  while (i < text.length) {
    const c = text[i];
    const next = text[i + 1];
    if (c === "/" && next === "/") {
      const end = text.indexOf("\n", i);
      blank(end < 0 ? text.length : end);
    } else if (c === "/" && next === "*") {
      const end = text.indexOf("*/", i + 2);
      blank(end < 0 ? text.length : end + 2);
    } else if (c === "r" && /^r#*"/.test(text.slice(i, i + 12)) && !/[A-Za-z0-9_]/.test(text[i - 1] ?? "")) {
      // A Rust raw string: r"…", r#"…"#.
      const hashes = /^r(#*)"/.exec(text.slice(i, i + 12))![1];
      const end = text.indexOf(`"${hashes}`, i + 2 + hashes.length);
      blank(end < 0 ? text.length : end + 1 + hashes.length);
    } else if (c === '"' || c === "`") {
      let j = i + 1;
      while (j < text.length && text[j] !== c) j += text[j] === "\\" ? 2 : 1;
      blank(j + 1);
    } else if (c === "'") {
      // A character literal ('a', '\n', '{'), not a lifetime ('a) or a label.
      const m = /^'(\\.[^']*|[^'\\])'/.exec(text.slice(i, i + 12));
      if (m) blank(i + m[0].length);
      else out += text[i++];
    } else {
      out += text[i++];
    }
  }
  return out;
}

/** The functions of `text` (Rust or TypeScript) of more than `over` lines, by name. */
export function longFunctions(text: string, over = FUNCTION_LINES): { name: string; lines: number }[] {
  const lines = code(text).split("\n");
  const found: { name: string; lines: number }[] = [];
  const start = /^\s*(?:pub(?:\([^)]*\))?\s+)?(?:export\s+)?(?:default\s+)?(?:async\s+)?(?:const\s+)?(?:unsafe\s+)?(?:extern\s+"?[^"\s]*"?\s+)?(?:fn|function\*?)\s+([A-Za-z_][A-Za-z0-9_]*)/;
  for (let at = 0; at < lines.length; at++) {
    const name = start.exec(lines[at])?.[1];
    if (!name) continue;
    // To the brace that closes the one its body opens with. Braces inside the
    // parameters' brackets are types' (TypeScript's `(a: { b: number })`), and so is
    // a closed pair with another brace straight after it (`): { ok: boolean } {`).
    // A declaration with no body (a trait's, ending in `;`) has none.
    let depth = 0;
    let round = 0;
    let opened = false;
    let end = at;
    scan: for (; end < lines.length; end++) {
      const line = lines[end];
      for (let i = 0; i < line.length; i++) {
        const ch = line[i];
        if (ch === "(") round++;
        else if (ch === ")") round--;
        else if (round > 0 && !opened) continue;
        else if (ch === "{") {
          depth++;
          opened = true;
        } else if (ch === "}") {
          depth--;
          if (opened && depth === 0) {
            if (/^\s*\{/.test(line.slice(i + 1))) opened = false;
            else break scan;
          }
        } else if (ch === ";" && !opened && depth === 0) {
          break scan;
        }
      }
    }
    if (opened && end - at + 1 > over) found.push({ name, lines: end - at + 1 });
  }
  return found;
}

/** What's over the limits in the file `path` holding `text`. */
export function measure(path: string, text: string): Long[] {
  const out: Long[] = [];
  const count = text.split("\n").length - (text.endsWith("\n") ? 1 : 0);
  if (count > FILE_LINES) out.push({ key: path, lines: count });
  // Two functions of one name in a file (methods of two types): the longer stands for both.
  const byName = new Map<string, number>();
  for (const f of longFunctions(text)) byName.set(f.name, Math.max(byName.get(f.name) ?? 0, f.lines));
  for (const [name, lines] of byName) out.push({ key: `${path}::${name}`, lines });
  return out;
}

export interface Verdict {
  /** Over the limit and not on the list. */
  fresh: Long[];
  /** On the list, and longer than it allows. */
  grown: (Long & { allowed: number })[];
  /** On the list, and shorter than it allows (or gone): the list can come down. */
  shrunk: { key: string; allowed: number; lines: number }[];
}

/** Today's long files and functions against the list of those allowed. */
export function compare(today: Long[], allowed: Record<string, number>): Verdict {
  const now = new Map(today.map((l) => [l.key, l.lines]));
  const fresh = today.filter((l) => !(l.key in allowed));
  const grown = today.filter((l) => l.key in allowed && l.lines > allowed[l.key]).map((l) => ({ ...l, allowed: allowed[l.key] }));
  const shrunk = Object.entries(allowed)
    .filter(([key, was]) => (now.get(key) ?? 0) < was)
    .map(([key, was]) => ({ key, allowed: was, lines: now.get(key) ?? 0 }));
  return { fresh, grown, shrunk };
}

/** The list after `--update`: entries lowered or dropped, and with `add`, new ones taken on. */
export function updated(today: Long[], allowed: Record<string, number>, add: boolean): Record<string, number> {
  const out: Record<string, number> = {};
  for (const l of [...today].sort((a, b) => a.key.localeCompare(b.key))) {
    if (l.key in allowed) out[l.key] = Math.min(l.lines, allowed[l.key]);
    else if (add) out[l.key] = l.lines;
  }
  return out;
}

const ROOTS = ["crates", "sdk/src", "apps", "tools"];
const SKIP = /(^|\/)(node_modules|target|dist|third_party|vendor)(\/|$)|\.d\.ts$|\/protocol\.ts$/;

function sources(root: string, dir: string, out: string[] = []): string[] {
  for (const entry of readdirSync(join(root, dir), { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (SKIP.test(path)) continue;
    if (entry.isDirectory()) sources(root, path, out);
    else if (/\.(rs|ts)$/.test(entry.name)) out.push(path);
  }
  return out;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const repo = resolve(fileURLToPath(import.meta.url), "../..");
  const listPath = join(repo, "tools/size-limits.json");
  const allowed = JSON.parse(readFileSync(listPath, "utf8")) as Record<string, number>;
  const today = ROOTS.flatMap((r) => sources(repo, r)).flatMap((p) => measure(relative(repo, join(repo, p)), readFileSync(join(repo, p), "utf8")));
  if (process.argv.includes("--update")) {
    const next = updated(today, allowed, process.argv.includes("--add"));
    writeFileSync(listPath, `${JSON.stringify(next, null, 2)}\n`);
    console.log(`${Object.keys(next).length} entries in tools/size-limits.json (${Object.keys(allowed).length} before).`);
  } else {
    const { fresh, grown, shrunk } = compare(today, allowed);
    const where = (key: string) => `file=${key.split("::")[0]}`;
    const what = (key: string) => (key.includes("::") ? `function ${key.split("::")[1]}` : "this file");
    const limit = (key: string) => (key.includes("::") ? FUNCTION_LINES : FILE_LINES);
    for (const l of fresh) console.log(`::warning ${where(l.key)}::${what(l.key)} is ${l.lines} lines; the limit is ${limit(l.key)} (tools/size-limits.ts). Split it, or say why not in the pull request.`);
    for (const l of grown) console.log(`::warning ${where(l.key)}::${what(l.key)} grew to ${l.lines} lines from ${l.allowed}; it was already over the limit of ${limit(l.key)} (tools/size-limits.ts).`);
    for (const l of shrunk) console.log(`${l.key} is down to ${l.lines} from ${l.allowed}: run node tools/size-limits.ts --update to keep it there.`);
    console.log(`${today.length} over the limits (${FILE_LINES} lines a file, ${FUNCTION_LINES} a function): ${fresh.length} new, ${grown.length} grown, ${shrunk.length} shrunk.`);
  }
}
