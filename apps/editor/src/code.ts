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
