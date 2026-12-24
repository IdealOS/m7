// Merging text typed here with text that synced in: what changed between two
// texts, and one text with both sides' changes. The caret keeps its place.
//
// Texts are lists of characters. A character is a code point, as the database
// counts them, or a CRLF line break, which a text field shows as one "\n".

import { changeBetween } from "../../../apps/editor/src/text.ts";

export type Chars = readonly string[];

/** `del` characters at `at` replaced by `insert`. */
export interface Hunk {
  at: number;
  del: number;
  insert: Chars;
}

export const charsOf = (text: string): Chars => text.match(/\r\n|[^]/gu) ?? [];

/** The text as a text field shows it. */
export const displayed = (chars: Chars): string => chars.map((c) => (c.startsWith("\r") ? "\n" : c)).join("");

/** `chars` after the change that made a text field's text `value`. Line breaks it didn't touch stay as they were. */
export function retyped(chars: Chars, value: string): Chars {
  const c = changeBetween(displayed(chars), value);
  return [...chars.slice(0, c.at), ...c.insert, ...chars.slice(c.at + c.delete)];
}

/** Past this many differences, the exact changes aren't worth finding. */
const MAX_EDITS = 400;

/** The fewest insertions and deletions that turn `a` into `b` (Myers' algorithm), or null if there are too many. */
function shortest(a: Chars, b: Chars): Hunk[] | null {
  const [n, m] = [a.length, b.length];
  // For each number of edits, how far along `a` each diagonal (x - y) gets.
  const trace: Map<number, number>[] = [];
  let far = new Map([[1, 0]]);
  const down = (v: Map<number, number>, k: number, d: number) =>
    k === -d || (k !== d && (v.get(k - 1) ?? -1) < (v.get(k + 1) ?? -1));
  const from = (v: Map<number, number>, k: number, d: number) =>
    down(v, k, d) ? (v.get(k + 1) ?? 0) : (v.get(k - 1) ?? 0) + 1;
  for (let d = 0; d <= Math.min(n + m, MAX_EDITS); d++) {
    trace.push(far);
    const next = new Map(far);
    for (let k = -d; k <= d; k += 2) {
      let x = from(next, k, d);
      while (x < n && x - k < m && a[x] === b[x - k]) x++;
      next.set(k, x);
      if (x >= n && x - k >= m) return walkBack(d);
    }
    far = next;
  }
  return null;

  function walkBack(edits: number): Hunk[] {
    const hunks: { at: number; del: number; insert: string[] }[] = [];
    let [x, y] = [n, m];
    for (let d = edits; d > 0; d--) {
      const v = trace[d];
      const k = x - y;
      const inserted = down(v, k, d);
      const px = inserted ? (v.get(k + 1) ?? 0) : (v.get(k - 1) ?? 0);
      const py = px - (inserted ? k + 1 : k - 1);
      const last = hunks[0];
      // Where the edit leaves off in `a`: it joins the hunk that starts there.
      const end = inserted ? px : px + 1;
      const hunk = last && last.at === end ? last : { at: end, del: 0, insert: [] };
      if (hunk !== last) hunks.unshift(hunk);
      if (inserted) hunk.insert.unshift(b[py]);
      else {
        hunk.at = px;
        hunk.del++;
      }
      [x, y] = [px, py];
    }
    return hunks;
  }
}

/** The lines of `chars`, each with its line break. */
function linesOf(chars: Chars): string[] {
  const lines: string[] = [];
  let line = "";
  for (const c of chars) {
    line += c;
    if (c.endsWith("\n")) {
      lines.push(line);
      line = "";
    }
  }
  if (line) lines.push(line);
  return lines;
}

/** What to change in `a` to make it `b`, in order. Whole lines are compared
 * first, so a long passage added on another device is one change. */
export function changes(a: Chars, b: Chars): Hunk[] {
  let start = 0;
  while (start < a.length && start < b.length && a[start] === b[start]) start++;
  let end = 0;
  while (end < Math.min(a.length, b.length) - start && a[a.length - 1 - end] === b[b.length - 1 - end]) end++;
  const [from, to] = [a.slice(start, a.length - end), b.slice(start, b.length - end)];
  if (from.length === 0 && to.length === 0) return [];
  const whole: Hunk = { at: start, del: from.length, insert: to };
  if (from.length === 0 || to.length === 0) return [whole];
  // Back out to whole lines, or a line that's the same in both could look different.
  while (start > 0 && !a[start - 1].endsWith("\n")) start--;
  while (end > 0 && !a[a.length - end - 1].endsWith("\n")) end--;
  const lines = linesOf(a.slice(start, a.length - end));
  const byLine = shortest(lines, linesOf(b.slice(start, b.length - end)));
  if (!byLine) return [whole];
  const starts = [start];
  for (const l of lines) starts.push(starts[starts.length - 1] + charsOf(l).length);
  return byLine.flatMap(({ at, del, insert }): Hunk[] => {
    const [first, last] = [starts[at], starts[at + del]];
    const now = insert.flatMap((l) => [...charsOf(l)]);
    const within = shortest(a.slice(first, last), now);
    if (!within) return [{ at: first, del: last - first, insert: now }];
    return within.map((h) => ({ ...h, at: h.at + first }));
  });
}

/** Changes this close together are sent as one. */
const NEAR = 4;

/** The first change in `a` on the way to `b`, with any right next to it. */
export function firstChange(a: Chars, b: Chars): Hunk | null {
  const [first, ...rest] = changes(a, b);
  if (!first) return null;
  let hunk = first;
  for (const h of rest) {
    const end = hunk.at + hunk.del;
    if (h.at - end > NEAR) break;
    const insert = [...hunk.insert, ...a.slice(end, h.at), ...h.insert];
    hunk = { at: hunk.at, del: h.at + h.del - hunk.at, insert };
  }
  return hunk;
}

/** `base` with what changed on the way to `mine` and to `theirs`. Each caret, a
 * position in `mine`, stays right after the character it was after. */
export function merge(
  base: Chars,
  mine: Chars,
  theirs: Chars,
  carets: readonly number[] = [],
): { chars: Chars; carets: number[] } {
  const sides = [changes(base, mine), changes(base, theirs)];
  const chars: string[] = [];
  // How many characters of `mine` have been passed, and where that is in the result.
  let passed = 0;
  const places = [0];
  const pass = () => (places[++passed] = chars.length);
  const next = [0, 0];
  const goneUntil = [0, 0];
  for (let i = 0; i <= base.length; i++) {
    sides.forEach((hunks, side) => {
      const h = hunks[next[side]];
      if (h?.at !== i) return;
      next[side]++;
      goneUntil[side] = i + h.del;
      for (const c of h.insert) {
        chars.push(c);
        if (side === 0) pass();
      }
    });
    if (i === base.length) break;
    const mineHas = i >= goneUntil[0];
    if (mineHas && i >= goneUntil[1]) chars.push(base[i]);
    if (mineHas) pass();
  }
  return { chars, carets: carets.map((c) => places[Math.min(c, passed)]) };
}
