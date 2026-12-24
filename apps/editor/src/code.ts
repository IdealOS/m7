// Code editing in the Editor, apart from the widgets so it can be tested: a
// document's indent (tabs or spaces, guessed from its text unless it was
// chosen), and where "Go to line" goes.
//
// Positions are characters (code points), as in text.ts.

import type { Doc } from "@idealos/sdk";
import type { Format } from "./library.ts";

/** One level of indent: a tab, or so many spaces. */
export type Indent = "tabs" | 2 | 4 | 8;

/** The indents the status line offers, and what each is called there. */
export const INDENTS: readonly (readonly [Indent, string])[] = [
  ["tabs", "Tabs"],
  [2, "2 spaces"],
  [4, "4 spaces"],
  [8, "8 spaces"],
];

/** What Tab types for `i`: the text area's `tabs`. */
export function indentUnit(i: Indent): string {
  return i === "tabs" ? "\t" : " ".repeat(i);
}

export function indentName(i: Indent): string {
  return INDENTS.find(([k]) => k === i)?.[1] ?? "Tabs";
}

/** The indent called `name` in the status line's menu. */
export function indentNamed(name: string): Indent | undefined {
  return INDENTS.find(([, n]) => n === name)?.[0];
}

/** The indent chosen for document `d` (its `indent`), if one was. */
export function chosenIndent(d: Doc): Indent | undefined {
  return INDENTS.find(([k]) => k === d.data.indent)?.[0];
}

/**
 * The indent `text` uses: tabs if more lines start with a tab than with
 * spaces, otherwise the step most often seen between one indented line and
 * the next (2, 4 or 8). Text with no indents gets what `format` usually has:
 * tabs in Go, four spaces elsewhere.
 */
export function guessIndent(text: string, format: Format): Indent {
  let tabbed = 0;
  let spaced = 0;
  const steps = new Map<number, number>();
  let last = 0;
  for (const line of text.split("\n")) {
    if (line.trim() === "") continue;
    if (line.startsWith("\t")) {
      tabbed++;
      continue;
    }
    const width = line.length - line.trimStart().length;
    if (width > 0) spaced++;
    const step = Math.abs(width - last);
    if (step > 0) steps.set(step, (steps.get(step) ?? 0) + 1);
    last = width;
  }
  if (tabbed > spaced) return "tabs";
  if (spaced === 0) return format === "go" ? "tabs" : 4;
  let best: Indent = 4;
  let most = 0;
  for (const size of [2, 4, 8] as const) {
    const n = steps.get(size) ?? 0;
    if (n > most) [best, most] = [size, n];
  }
  return best;
}

/** Where "Go to line" was asked to go: `42`, or `42:7` for a column too
 * (each from 1). Null for anything else. */
export function parseLineCol(s: string): { line: number; col: number } | null {
  const m = /^\s*(\d+)\s*(?:[:,]\s*(\d+)\s*)?$/.exec(s);
  if (!m) return null;
  const line = Number(m[1]);
  const col = m[2] === undefined ? 1 : Number(m[2]);
  return line >= 1 && col >= 1 ? { line, col } : null;
}

/** The character at line `line`, column `col` of `text` (each from 1): kept to
 * the last line, and to the end of the line. */
export function indexAt(text: string, line: number, col: number): number {
  const lines = text.split("\n");
  const n = Math.min(Math.max(line, 1), lines.length);
  let at = 0;
  for (let i = 0; i < n - 1; i++) at += [...lines[i]].length + 1;
  return at + Math.min(Math.max(col, 1) - 1, [...lines[n - 1]].length);
}

/** A named thing defined in code (a function, a type), or a Markdown heading:
 * what the Symbols list shows, and the line it's on (from 1). */
export interface CodeSymbol {
  name: string;
  kind: string;
  line: number;
  /** How deep it's indented (a method under its class), in characters. */
  depth: number;
}

const NAME = String.raw`([A-Za-z_$][\w$]*)`;

/** What defines a symbol in each format: a pattern whose first group is the
 * name, and what kind of thing it is. Only the start of a line is looked at
 * (after the indent), so calls and uses never count. */
const DEFINES: Partial<Record<Format, readonly (readonly [RegExp, string])[]>> = {
  rust: [
    [new RegExp(String.raw`^(?:pub(?:\([^)]*\))?\s+)?(?:const\s+|async\s+|unsafe\s+|extern\s+"[^"]*"\s+)*fn\s+${NAME}`), "function"],
    [new RegExp(String.raw`^(?:pub(?:\([^)]*\))?\s+)?(struct|enum|trait|union|type|mod)\s+${NAME}`), "type"],
    [new RegExp(String.raw`^(?:pub(?:\([^)]*\))?\s+)?macro_rules!\s+${NAME}`), "macro"],
    [/^impl(?:<[^>]*>)?\s+(.+?)\s*(?:where\b.*)?\{?\s*$/, "impl"],
  ],
  javascript: [
    [new RegExp(String.raw`^(?:export\s+)?(?:default\s+)?(?:async\s+)?function\s*\*?\s*${NAME}`), "function"],
    [new RegExp(String.raw`^(?:export\s+)?(?:default\s+)?(?:abstract\s+)?class\s+${NAME}`), "class"],
    [new RegExp(String.raw`^(?:export\s+)?(?:const|let|var)\s+${NAME}\s*=\s*(?:async\s+)?(?:function\b|\([^)]*\)\s*=>|${NAME}\s*=>)`), "function"],
    [new RegExp(String.raw`^(?:(?:static|async|get|set|public|private|protected|readonly)\s+)*${NAME}\s*\([^)]*\)\s*(?::[^{]*)?\{\s*$`), "method"],
  ],
  python: [
    [new RegExp(String.raw`^(?:async\s+)?def\s+${NAME}`), "function"],
    [new RegExp(String.raw`^class\s+${NAME}`), "class"],
  ],
  shell: [
    [new RegExp(String.raw`^(?:function\s+)?${NAME}\s*\(\s*\)`), "function"],
    [new RegExp(String.raw`^function\s+${NAME}`), "function"],
  ],
  css: [[/^([^{}@;/][^{};]*?)\s*\{/, "rule"]],
  c: [
    [/^(?:typedef\s+)?(struct|enum|union)\s+([A-Za-z_]\w*)\s*\{?\s*$/, "type"],
    [/^(?!(?:if|for|while|switch|return|else|do)\b)[A-Za-z_][\w\s*]*?\b([A-Za-z_]\w*)\s*\([^;]*\)\s*\{?\s*$/, "function"],
    [/^#define\s+([A-Za-z_]\w*)/, "macro"],
  ],
  go: [
    [/^func\s+(?:\([^)]*\)\s*)?([A-Za-z_]\w*)/, "function"],
    [/^type\s+([A-Za-z_]\w*)/, "type"],
  ],
};
DEFINES.typescript = [
  ...DEFINES.javascript!,
  [new RegExp(String.raw`^(?:export\s+)?(?:declare\s+)?(interface|type|enum|namespace)\s+${NAME}`), "type"],
];

/** Keywords a C function pattern might take for a name. */
const NOT_NAMES = new Set(["if", "for", "while", "switch", "return", "else", "do", "sizeof", "catch", "constructor"]);

/**
 * The symbols defined in `text` of `format`, in order: functions, types,
 * classes and their methods, CSS rules, and Markdown headings. Lines in a
 * block comment are skipped, roughly (`/*` to `*\/`).
 */
export function symbolsOf(text: string, format: Format): CodeSymbol[] {
  const lines = text.split("\n");
  const out: CodeSymbol[] = [];
  if (format === "markdown") {
    let fenced = false;
    lines.forEach((line, i) => {
      if (/^\s*(```|~~~)/.test(line)) fenced = !fenced;
      const m = !fenced && /^(#{1,6})\s+(.+?)\s*#*\s*$/.exec(line);
      if (m) out.push({ name: m[2], kind: `heading ${m[1].length}`, line: i + 1, depth: (m[1].length - 1) * 2 });
    });
    return out;
  }
  const patterns = DEFINES[format];
  if (!patterns) return out;
  let comment = false;
  lines.forEach((line, i) => {
    const rest = line.trimStart();
    if (comment) {
      if (rest.includes("*/")) comment = false;
      return;
    }
    if (rest.startsWith("/*") && !rest.includes("*/")) comment = true;
    if (rest.startsWith("//") || rest.startsWith("#!") || rest.startsWith("/*")) return;
    if (format !== "c" && rest.startsWith("#")) return;
    for (const [re, kind] of patterns) {
      const m = re.exec(rest);
      if (!m) continue;
      // The name is the last group the pattern caught (the first may be a word
      // like `struct`, which then says the kind).
      const groups = m.slice(1).filter((g) => g !== undefined);
      const name = groups[groups.length - 1]?.trim();
      if (!name || NOT_NAMES.has(name)) continue;
      const said = groups.length > 1 && /^[a-z]+$/.test(groups[0]) ? groups[0] : kind;
      out.push({ name, kind: said, line: i + 1, depth: line.length - rest.length });
      break;
    }
  });
  return out;
}
