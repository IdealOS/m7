// Save the layout inspector's edits to an app's TypeScript source:
//
//   node tools/ui-save.ts apps/counter [--window N | --app ID] [--socket PATH] [--dry-run]
//   ssh pi osctl inspect tree --app ID --json yes | node tools/ui-save.ts apps/x --tree -
//
// With --json it prints what it did as `{ dry_run, items: [Item] }` and exits 0
// even if some edits weren't saved (devd answers the Inspector's Save with it).
//
// What `osctl inspect set` or the Inspector app changed lives in the compositor
// and is lost when the app restarts. This reads the window's tree (from osctl, or
// a saved `inspect tree --json yes`), and for each changed prop finds the call
// that made the node (the SDK sends it as `debug_src`: the source file, line and
// column, as app-host runs apps from their sources; or, for a bundle, a line and
// column that dist/app.js.map leads back to the source) and writes the new value
// into that call's props: `label({ text: "Count" })` becomes `label({ text:
// "Total" })`; a prop it didn't have is added, and one removed is taken out.
//
// Only values written out as literals are changed. A prop the app computes
// (`text: () => \`Count: ${n()}\``), sets from a variable, or passes in a props
// object it didn't write out there is reported, with where it is, and left for
// you: the edit shows what you wanted, the code decides how. A call made for many
// nodes (a list's rows) is one place in the source, so it changes them all; two
// different edits to it are reported as a conflict. Nothing is installed: the
// scanner below reads just enough TypeScript to find a call's props.

import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { basename, dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), "..");

// --- Source maps ---------------------------------------------------------------------

/** A place in a source file, 1-based. */
export interface Place {
  source: string;
  line: number;
  col: number;
}

const B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/** A segment's numbers from its base64 VLQ text. */
function vlq(text: string): number[] {
  const out: number[] = [];
  let value = 0;
  let shift = 0;
  for (const ch of text) {
    const digit = B64.indexOf(ch);
    if (digit < 0) throw new Error(`not a source map: ${JSON.stringify(ch)} in mappings`);
    value += (digit & 31) << shift;
    if (digit & 32) {
      shift += 5;
      continue;
    }
    out.push(value & 1 ? -(value >>> 1) : value >>> 1);
    value = 0;
    shift = 0;
  }
  return out;
}

/**
 * Where generated line `line`, column `col` (1-based) came from, by a version 3
 * source map: the segment at or before the column on that line.
 */
export function lookup(map: { sources: string[]; mappings: string }, line: number, col: number): Place | undefined {
  let source = 0;
  let srcLine = 0;
  let srcCol = 0;
  const lines = map.mappings.split(";");
  let found: Place | undefined;
  for (let l = 0; l < lines.length && l < line; l++) {
    let genCol = 0;
    for (const seg of lines[l].split(",")) {
      if (seg === "") continue;
      const n = vlq(seg);
      genCol += n[0];
      if (n.length < 4) continue;
      source += n[1];
      srcLine += n[2];
      srcCol += n[3];
      if (l === line - 1 && genCol <= col - 1) {
        found = { source: map.sources[source], line: srcLine + 1, col: srcCol + 1 };
      }
    }
  }
  return found;
}

// --- Where a node was made ------------------------------------------------------------

/** A node's `debug_src` as a place in a source file, or why it can't be. */
export type Located =
  | { file: string; line: number; col: number; /** When the app was built (ms), if known. */ built?: number }
  | { error: string };

/**
 * Where `src` (a node's `debug_src`) is, for the app in `appDir`. An app run from
 * its sources gives `FILE:LINE:COL`, FILE its path from the repository, and
 * that's the place itself (app-host strips types without moving anything). A
 * bundle gives `LINE:COL` in the bundle, which `dist/app.js.map` leads back to
 * the source. A source file named outright must be in the repository.
 */
export function locate(appDir: string, src: string, repo = REPO): Located {
  const named = /^(.+\.m?ts):(\d+)(?::(\d+))?$/.exec(src);
  if (named) {
    // An app kept outside the repository is named as if it were in apps/ (tools/build-app.ts).
    const own = `apps/${basename(resolve(appDir))}/`;
    const away = relative(repo, resolve(appDir)).split("/")[0] === ".." && named[1].startsWith(own);
    const file = away ? resolve(appDir, named[1].slice(own.length)) : resolve(repo, named[1]);
    if (away && relative(resolve(appDir), file).split("/")[0] === "..") return { error: `${named[1]} is outside the app's folder` };
    if (!away && (relative(repo, file).split("/")[0] === ".." || named[1].startsWith("/"))) return { error: `${named[1]} is outside the repository` };
    if (!existsSync(file)) return { error: `${named[1]} is gone` };
    const packed = join(appDir, "dist", "sources.json");
    return { file, line: Number(named[2]), col: Number(named[3] ?? 1), built: existsSync(packed) ? statSync(packed).mtimeMs : undefined };
  }
  const [line, col] = src.split(":").map(Number);
  if (!Number.isFinite(line) || line < 1) return { error: `${JSON.stringify(src)} isn't a place in the app` };
  const mapPath = join(appDir, "dist", "app.js.map");
  if (!existsSync(mapPath)) return { error: `${relative(repo, mapPath)} is missing: a place in a bundle needs its source map` };
  const map = JSON.parse(readFileSync(mapPath, "utf8")) as { sources: string[]; mappings: string };
  const place = lookup(map, line, col || 1);
  if (!place) return { error: `the source map has nothing at ${src}; is the app running the build in dist/?` };
  const file = resolve(appDir, "dist", place.source);
  return { file, line: place.line, col: place.col, built: statSync(mapPath).mtimeMs };
}

// --- Reading just enough TypeScript ------------------------------------------------

/** The index just past the string, template or comment starting at `i`, or `i` if none does. */
function skipToken(t: string, i: number): number {
  const c = t[i];
  if (c === '"' || c === "'") {
    for (let j = i + 1; j < t.length; j++) {
      if (t[j] === "\\") j++;
      else if (t[j] === c) return j + 1;
      else if (t[j] === "\n") break;
    }
    throw new Error("a string doesn't end");
  }
  if (c === "`") {
    for (let j = i + 1; j < t.length; j++) {
      if (t[j] === "\\") j++;
      else if (t[j] === "`") return j + 1;
      else if (t[j] === "$" && t[j + 1] === "{") j = closing(t, j + 1);
    }
    throw new Error("a template doesn't end");
  }
  if (c === "/" && t[i + 1] === "/") {
    const end = t.indexOf("\n", i);
    return end < 0 ? t.length : end;
  }
  if (c === "/" && t[i + 1] === "*") {
    const end = t.indexOf("*/", i + 2);
    if (end < 0) throw new Error("a comment doesn't end");
    return end + 2;
  }
  return i;
}

/** The index of the bracket that closes the one at `open`. */
function closing(t: string, open: number): number {
  let depth = 0;
  for (let i = open; i < t.length; ) {
    const past = skipToken(t, i);
    if (past !== i) {
      i = past;
      continue;
    }
    const c = t[i];
    if (c === "(" || c === "[" || c === "{") depth++;
    else if (c === ")" || c === "]" || c === "}") {
      depth--;
      if (depth === 0) return i;
    }
    i++;
  }
  throw new Error("a bracket isn't closed");
}

/** Past whitespace and comments from `i`. */
function skipSpace(t: string, i: number): number {
  for (;;) {
    while (i < t.length && /\s/.test(t[i])) i++;
    const past = t[i] === "/" ? skipToken(t, i) : i;
    if (past === i) return i;
    i = past;
  }
}

/** One entry of an object literal: `key: value`, or something else (`...rest`, `key`, a method). */
interface Entry {
  /** Where it starts and ends, past whitespace and comments. */
  start: number;
  end: number;
  key?: string;
  /** For `key: value`, where the value starts and ends. */
  value?: [number, number];
  /** The index of the comma after it, if there is one. */
  comma?: number;
}

/** The entries of the object literal whose `{` is at `open`, and the index of its `}`. */
function entries(t: string, open: number): { close: number; list: Entry[] } {
  const close = closing(t, open);
  const list: Entry[] = [];
  let from = open + 1;
  let colon = -1;
  const finish = (to: number, comma?: number) => {
    const start = skipSpace(t, from);
    let end = to;
    while (end > start && /\s/.test(t[end - 1])) end--;
    if (start < end) {
      const e: Entry = { start, end, comma };
      const keyText = (colon >= 0 ? t.slice(start, colon) : t.slice(start, end)).trim();
      const key = /^[A-Za-z_$][\w$]*$/.exec(keyText)?.[0] ?? /^["']([\w$-]+)["']$/.exec(keyText)?.[1];
      if (key !== undefined) e.key = key;
      if (colon >= 0 && key !== undefined) e.value = [skipSpace(t, colon + 1), end];
      list.push(e);
    } else if (comma !== undefined && list.length > 0) {
      list[list.length - 1].comma ??= comma;
    }
    colon = -1;
  };
  let depth = 0;
  for (let i = open + 1; i < close; ) {
    const past = skipToken(t, i);
    if (past !== i) {
      i = past;
      continue;
    }
    const c = t[i];
    if (c === "(" || c === "[" || c === "{") depth++;
    else if (c === ")" || c === "]" || c === "}") depth--;
    else if (depth === 0 && c === ":" && colon < 0) colon = i;
    else if (depth === 0 && c === ",") {
      finish(i, i);
      from = i + 1;
    }
    i++;
  }
  finish(close);
  return { close, list };
}

/** Whether `v` is a value written out, which can be replaced by another. */
function isLiteral(v: string): boolean {
  const num = String.raw`-?\d+(?:\.\d+)?`;
  return (
    /^"(?:[^"\\\n]|\\.)*"$/.test(v) ||
    /^'(?:[^'\\\n]|\\.)*'$/.test(v) ||
    /^`(?:[^`$\\]|\$(?!\{))*`$/.test(v) ||
    new RegExp(`^${num}$`).test(v) ||
    v === "true" ||
    v === "false" ||
    new RegExp(String.raw`^\[\s*(?:${num}\s*(?:,\s*${num}\s*)*,?\s*)?\]$`).test(v)
  );
}

/** A value as TypeScript: strings in double quotes, lists spaced. */
export function literal(v: unknown): string {
  if (Array.isArray(v)) return `[${v.map(literal).join(", ")}]`;
  return JSON.stringify(v);
}

/** The offset of 1-based line `line`, column `col` in `t`. */
function offsetOf(t: string, line: number, col: number): number {
  let at = 0;
  for (let l = 1; l < line; l++) {
    const nl = t.indexOf("\n", at);
    if (nl < 0) throw new Error(`there's no line ${line}`);
    at = nl + 1;
  }
  return at + col - 1;
}

/** 1-based line of offset `i` in `t`. */
function lineOf(t: string, i: number): number {
  let n = 1;
  for (let j = t.indexOf("\n"); j >= 0 && j < i; j = t.indexOf("\n", j + 1)) n++;
  return n;
}

// --- Which call made a node --------------------------------------------------------
//
// QuickJS doesn't say where a call starts: a frame's column is the last place it
// marked before the call, which for `hstack({ gap: 4 }, label(...), button(...))`
// is the last argument, `button(`. So a stack and the last thing made in its
// arguments come with the same `debug_src`, and the call there is the innermost
// one. Which call made a node is told by its type: from that place, out through
// the calls around it, the first `hstack(` (the node's kind, as `textField` is
// `text_field`). Stacks inside stacks share it too, so each is looked for past
// the call of the one in it: `chain` lists the kinds from the innermost out.

/** Node kinds whose SDK function isn't named for them. */
const BUILDERS: Record<string, string[]> = { vlist: ["virtualList", "table"] };

/** Whether a call to `name` makes a node of kind `kind`. */
function makes(name: string, kind: string): boolean {
  const norm = (s: string) => s.toLowerCase().replace(/_/g, "");
  return norm(name) === norm(kind) || (BUILDERS[kind]?.includes(name) ?? false);
}

/** A call in the source: where its callee starts, its name (the last part of `ui.hstack`), and its `(`. */
interface Call {
  start: number;
  name: string;
  open: number;
}

/** The call whose callee starts at `i`, if one does. */
function callAt(t: string, i: number): Call | undefined {
  const callee = /^[A-Za-z_$][\w$.]*/.exec(t.slice(i, i + 200));
  if (!callee) return undefined;
  let open = skipSpace(t, i + callee[0].length);
  if (t[open] === "<") open = skipSpace(t, closingAngle(t, open) + 1);
  if (t[open] !== "(") return undefined;
  return { start: i, name: callee[0].slice(callee[0].lastIndexOf(".") + 1), open };
}

/** The calls whose parentheses are open at `at`, innermost first. */
function callsAround(t: string, at: number): Call[] {
  const open: (Call | null)[] = [];
  for (let i = 0; i < at; ) {
    const past = skipToken(t, i);
    if (past !== i) {
      i = past;
      continue;
    }
    const c = t[i];
    if (c === "(") open.push(calleeBefore(t, i));
    else if (c === "[" || c === "{") open.push(null);
    else if (c === ")" || c === "]" || c === "}") open.pop();
    i++;
  }
  return open.filter((c): c is Call => c !== null).reverse();
}

/** The call whose `(` is at `paren`, by the name before it; null for a `(` that isn't a call's. */
function calleeBefore(t: string, paren: number): Call | null {
  let j = paren - 1;
  while (j >= 0 && /\s/.test(t[j])) j--;
  if (t[j] === ">") {
    // Type arguments: back to their `<`.
    for (let depth = 0; j >= 0; j--) {
      if (t[j] === ">") depth++;
      else if (t[j] === "<" && --depth === 0) break;
    }
    j--;
    while (j >= 0 && /\s/.test(t[j])) j--;
  }
  const end = j + 1;
  while (j >= 0 && /[\w$.?]/.test(t[j])) j--;
  const callee = t.slice(j + 1, end).replace(/^[.?]+/, "");
  if (!/^[A-Za-z_$]/.test(callee)) return null;
  return { start: end - callee.length, name: callee.slice(callee.lastIndexOf(".") + 1), open: paren };
}

/**
 * The offset of the call that made a node, from the place its `debug_src` leads
 * to (`at`) and the kinds of the nodes there, innermost first, ending with its
 * own. A kind with no call to match (the SDK's `listStatus` makes an hstack) is
 * passed over, leaving the call found so far.
 */
export function findCall(t: string, at: number, chain: string[]): number {
  const around = callsAround(t, at);
  const here = callAt(t, at);
  let found: Call | undefined;
  for (const kind of chain) {
    const candidates = found === undefined ? [...(here ? [here] : []), ...around] : around.filter((c) => c.open < found!.start);
    found = candidates.find((c) => makes(c.name, kind)) ?? found;
  }
  return found?.start ?? at;
}

export type Patched = { text: string; line: number } | { error: string; line?: number };

/**
 * Set prop `prop` to `value` (null: remove it) in the call at `line`:`col` of
 * `t`, which must be `name({ ... })` with its props written out as an object.
 * With `chain` (the node's kinds, as `findCall` takes them), the call is the one
 * around that place that made the node. `line` in the answer is where the
 * change (or the problem) is.
 */
export function patchCall(t: string, line: number, col: number, prop: string, value: unknown, chain?: string[]): Patched {
  let i = offsetOf(t, line, col);
  if (chain) {
    i = findCall(t, i, chain);
    line = lineOf(t, i);
  }
  const callee = /^[A-Za-z_$][\w$.]*/.exec(t.slice(i, i + 200));
  if (!callee) return { error: "there's no call there; was the source changed since the app was built?", line };
  i = skipSpace(t, i + callee[0].length);
  if (t[i] === "<") i = skipSpace(t, closingAngle(t, i) + 1);
  if (t[i] !== "(") return { error: `${callee[0]} there isn't a call`, line };
  const arg = skipSpace(t, i + 1);
  if (t[arg] !== "{") return { error: `${callee[0]}'s props aren't written out there`, line };
  let parsed;
  try {
    parsed = entries(t, arg);
  } catch (e) {
    return { error: (e as Error).message, line };
  }
  const { close, list } = parsed;
  const entry = list.find((e) => e.key === prop);
  if (entry && !entry.value) return { error: `${prop} is set from a variable of that name`, line: lineOf(t, entry.start) };
  if (entry?.value) {
    const [vs, ve] = entry.value;
    const now = t.slice(vs, ve);
    if (!isLiteral(now)) {
      const how = /=>|^function\b/.test(now) ? "computed by a function, so it changes as the app runs" : "set from an expression";
      return { error: `${prop} is ${how}: ${short(now)}`, line: lineOf(t, vs) };
    }
    if (value !== null) return { text: t.slice(0, vs) + literal(value) + t.slice(ve), line: lineOf(t, vs) };
    // Taken out with its comma, or the comma before it if it's the last.
    const at = list.indexOf(entry);
    if (entry.comma !== undefined && at + 1 < list.length) {
      return { text: t.slice(0, entry.start) + t.slice(list[at + 1].start), line: lineOf(t, entry.start) };
    }
    const from = at > 0 && list[at - 1].comma !== undefined ? list[at - 1].comma! : entry.start;
    const to = entry.comma !== undefined && at > 0 ? entry.comma : entry.end;
    const text = t.slice(0, from) + t.slice(to);
    // `{ text: "x" }` with its only prop gone is `{}`.
    return { text: list.length === 1 ? text.slice(0, arg + 1) + text.slice(text.indexOf("}", arg)) : text, line: lineOf(t, from) };
  }
  if (value === null) return { error: `${prop} isn't there to take out`, line };
  const add = `${prop}: ${literal(value)}`;
  if (list.length === 0) return { text: `${t.slice(0, arg)}{ ${add} }${t.slice(close + 1)}`, line: lineOf(t, arg) };
  const last = list[list.length - 1];
  const multiline = t.slice(arg, close).includes("\n");
  const indent = multiline ? /[ \t]*$/.exec(t.slice(0, last.start))![0] : "";
  const insert = multiline ? `,\n${indent}${add}` : `, ${add}`;
  return { text: t.slice(0, last.end) + insert + t.slice(last.end), line: lineOf(t, last.end) + (multiline ? 1 : 0) };
}

/** The `>` closing the type arguments whose `<` is at `open`. */
function closingAngle(t: string, open: number): number {
  let depth = 0;
  for (let i = open; i < t.length; i++) {
    if (t[i] === "<") depth++;
    else if (t[i] === ">" && --depth === 0) return i;
  }
  return open;
}

function short(code: string): string {
  const one = code.replace(/\s+/g, " ");
  return one.length > 60 ? `${one.slice(0, 59)}…` : one;
}

// --- From the inspector's tree to edits ----------------------------------------------

/** What inspect_tree says of a node, as much as this needs. */
export interface TreeNode {
  id: number;
  type: string;
  system?: boolean;
  props: Record<string, unknown>;
  overridden?: Record<string, unknown>;
  children?: TreeNode[];
}

/** One prop to write: on the call at `src` (bundle `LINE:COL`), `prop` = `value`. */
export interface Edit {
  src: string;
  prop: string;
  value: unknown;
  /** The node, for messages: `label #2`. */
  node: string;
  /** The kinds of the nodes made at `src`, innermost first, ending with this one's (see `findCall`). */
  chain?: string[];
}

/**
 * The kinds of the nodes whose calls share `n`'s place, innermost first, ending
 * with `n`'s own: a child made at the same place was made in `n`'s arguments.
 */
export function chainOf(n: TreeNode): string[] {
  const src = n.props.debug_src;
  const inner = src === undefined ? undefined : n.children?.find((c) => c.props.debug_src === src);
  return inner ? [...chainOf(inner), n.type] : [n.type];
}

/** Longest string inspect_tree gives whole; past it, the text is cut with "…". */
const MAX_STRING = 200;

/** A changed prop that can't be saved: `what` (`label #2 text`) and why. */
export interface Problem {
  what: string;
  error: string;
}

/** The edits in a window's tree, and what can't be saved and why. */
export function editsFrom(root: TreeNode): { edits: Edit[]; problems: Problem[] } {
  const edits = new Map<string, Edit>();
  const problems: Problem[] = [];
  const walk = (n: TreeNode) => {
    const name = `${n.type} #${n.id}`;
    for (const prop of Object.keys(n.overridden ?? {})) {
      const src = n.props.debug_src;
      const value = n.props[prop] ?? null;
      if (typeof src !== "string") {
        problems.push({ what: `${name} ${prop}`, error: "the app wasn't built with an SDK that says where nodes are made" });
      } else if (typeof value === "string" && [...value].length > MAX_STRING && value.endsWith("…")) {
        problems.push({ what: `${name} ${prop}`, error: `over ${MAX_STRING} characters, too long to read back from the inspector` });
      } else {
        const chain = chainOf(n);
        const key = `${src} ${chain.join(" ")} ${prop}`;
        const before = edits.get(key);
        if (before && JSON.stringify(before.value) !== JSON.stringify(value)) {
          problems.push({
            what: `${name} ${prop}`,
            error: `made by the same call as ${before.node}, which was changed to ${literal(before.value)}, not ${literal(value)}`,
          });
        } else if (!before) {
          edits.set(key, { src, prop, value, node: name, chain });
        }
      }
    }
    for (const c of n.children ?? []) walk(c);
  };
  walk(root);
  return { edits: [...edits.values()], problems };
}

/** What became of one edit. */
export interface Outcome {
  edit: Edit;
  /** The file and line, relative to the app, when it was found. */
  where?: string;
  error?: string;
}

/**
 * Apply `edits` to the app in `appDir` (see [`locate`]). Returns the new
 * text of each file changed (written unless `dryRun`) and what became of each edit.
 */
export function save(appDir: string, edits: Edit[], dryRun: boolean): { outcomes: Outcome[]; files: Map<string, string> } {
  const outcomes: Outcome[] = [];
  const located: { edit: Edit; file: string; line: number; col: number }[] = [];
  for (const edit of edits) {
    const place = locate(appDir, edit.src);
    if ("error" in place) {
      outcomes.push({ edit, error: place.error });
      continue;
    }
    const file = place.file;
    const where = `${relative(appDir, file)}:${place.line}`;
    if (relative(join(REPO, "sdk"), file).split("/")[0] !== "..") {
      outcomes.push({ edit, where, error: "the SDK made this node itself; change the call to it in the app" });
    } else if (!existsSync(file)) {
      outcomes.push({ edit, where, error: "the file is gone since the app was built" });
    } else if (place.built !== undefined && statSync(file).mtimeMs > place.built) {
      outcomes.push({ edit, where, error: "the file changed since the app was built: rebuild it, run it, and edit again" });
    } else {
      located.push({ edit, file, line: place.line, col: place.col });
    }
  }
  // Each edit's call, by its node's kind: a stack shares its place with the last
  // node made in its arguments.
  for (const l of located) {
    if (!l.edit.chain) continue;
    const text = readFileSync(l.file, "utf8");
    let at: number;
    try {
      at = findCall(text, offsetOf(text, l.line, l.col), l.edit.chain);
    } catch {
      continue; // patchCall says what's wrong with the place
    }
    l.line = lineOf(text, at);
    l.col = at - text.lastIndexOf("\n", at - 1);
  }
  // Last in each file first, so an edit never moves the places of those still to do.
  located.sort((a, b) => a.file.localeCompare(b.file) || b.line - a.line || b.col - a.col);
  const files = new Map<string, string>();
  for (const { edit, file, line, col } of located) {
    const text = files.get(file) ?? readFileSync(file, "utf8");
    const r = patchCall(text, line, col, edit.prop, edit.value);
    const where = `${relative(appDir, file)}:${r.line ?? line}`;
    if ("error" in r) outcomes.push({ edit, where, error: r.error });
    else {
      files.set(file, r.text);
      outcomes.push({ edit, where });
    }
  }
  if (!dryRun) for (const [file, text] of files) writeFileSync(file, text);
  return { outcomes, files };
}

/**
 * One line of the report, as `--json` prints it (and devd answers the Inspector):
 * `what` is the node, prop and value (`label #2 text = "Hi"`), or just the node
 * and prop when it never got as far as the source; `where` is the file and line,
 * relative to the app, or the bundle's `LINE:COL` if the source map had nothing.
 */
export interface Item {
  saved: boolean;
  what: string;
  where?: string;
  error?: string;
}

/** What became of each edit, then what couldn't be tried, as report lines. */
export function report(outcomes: Outcome[], problems: Problem[]): Item[] {
  const items: Item[] = outcomes.map((o) => {
    const what = `${o.edit.node} ${o.edit.prop} = ${literal(o.edit.value)}`;
    return o.error ? { saved: false, what, where: o.where ?? o.edit.src, error: o.error } : { saved: true, what, where: o.where };
  });
  for (const p of problems) items.push({ saved: false, what: p.what, error: p.error });
  return items;
}

/** A report line as the command prints it. */
export function line(item: Item, dryRun: boolean): string {
  if (item.saved) return `${dryRun ? "would save" : "saved"}  ${item.where}  ${item.what}`;
  return item.where ? `not saved  ${item.where}  ${item.what}: ${item.error}` : `not saved  ${item.what}: ${item.error}`;
}

// --- The command ---------------------------------------------------------------------------

function usage(message: string): never {
  console.error(`ui-save: ${message}
usage: node tools/ui-save.ts APP_DIR [--window N | --app ID] [--socket PATH] [--tree FILE|-] [--dry-run] [--json]`);
  process.exit(2);
}

/** The window's tree: from `--tree` (a file, or - for standard input), or asked of osctl. */
function readTree(appDir: string, flags: Map<string, string>): TreeNode {
  const tree = flags.get("tree");
  let json: string;
  if (tree !== undefined) {
    json = readFileSync(tree === "-" ? 0 : tree, "utf8");
  } else {
    const local = join(REPO, "target", "debug", "osctl");
    const osctl = existsSync(local) ? local : "osctl";
    const args = flags.has("socket") ? ["--socket", flags.get("socket")!] : [];
    args.push("inspect", "tree", "--json", "yes");
    if (flags.has("window")) args.push("--window", flags.get("window")!);
    else {
      const id = flags.get("app") ?? (JSON.parse(readFileSync(join(appDir, "package.json"), "utf8")) as { idealos?: { id?: string } }).idealos?.id;
      if (!id) usage("pick the window with --window N or --app ID");
      args.push("--app", id);
    }
    try {
      json = execFileSync(osctl, args, { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
    } catch (e) {
      const said = String((e as { stderr?: string }).stderr ?? "").trim() || (e as Error).message;
      console.error(`ui-save: couldn't read the window's tree: ${said}`);
      process.exit(1);
    }
  }
  return (JSON.parse(json) as { root: TreeNode }).root;
}

function main(argv: string[]) {
  const [appDir, ...rest] = argv;
  if (!appDir || appDir.startsWith("--")) usage("which app? (its folder, apps/NAME)");
  const flags = new Map<string, string>();
  for (let i = 0; i < rest.length; i++) {
    const a = rest[i];
    if (a === "--dry-run" || a === "--json") flags.set(a.slice(2), "yes");
    else if (["--window", "--app", "--socket", "--tree"].includes(a) && i + 1 < rest.length) flags.set(a.slice(2), rest[++i]);
    else usage(`unknown argument ${a}`);
  }
  const dryRun = flags.has("dry-run");
  const json = flags.has("json");
  let items: Item[];
  try {
    const { edits, problems } = editsFrom(readTree(appDir, flags));
    items = edits.length === 0 ? report([], problems) : report(save(appDir, edits, dryRun).outcomes, problems);
  } catch (e) {
    if (!json) throw e;
    // devd passes this on to the Inspector: one line, not a stack.
    console.error(`ui-save: ${e instanceof Error ? e.message : String(e)}`);
    process.exit(1);
  }
  // With --json, what was and wasn't saved is in the answer, not the exit status.
  if (json) {
    console.log(JSON.stringify({ dry_run: dryRun, items }));
    return;
  }
  if (items.length === 0) {
    console.log("nothing to save: the inspector hasn't changed anything in that window");
    return;
  }
  for (const item of items) console.log(line(item, dryRun));
  if (items.some((i) => i.saved) && !dryRun) console.log("rebuild the app to run it from the source (osctl app install --watch does)");
  if (items.some((i) => !i.saved)) process.exit(1);
}

if (import.meta.url === `file://${process.argv[1]}`) main(process.argv.slice(2));
