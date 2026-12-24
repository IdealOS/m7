// Selecting text on a page: where a press lands among the page's lines, what's
// selected between two such places, the boxes that show it, and finding text a
// link names. Points are PDF points from the page's top left, as pdfd gives the
// lines. Apart from the UI so it can be tested.

/** A line of a page's text and where it is (as pdfd's `text` gives it). */
export interface Line {
  text: string;
  x0: number;
  y0: number;
  x1: number;
  y1: number;
  /** Where each character starts across the page. */
  xs: number[];
}

/** A place between characters: line `line`, before character `char` (its
 * count of characters: `chars(line)` is the line's end). */
export interface Pos {
  line: number;
  char: number;
}

/** A selection: from where it was pressed (`anchor`) to where it was dragged. */
export interface Selection {
  anchor: Pos;
  focus: Pos;
}

/** A box on the page, in points. */
export interface Box {
  x0: number;
  y0: number;
  x1: number;
  y1: number;
}

const chars = (l: Line) => l.xs.length;

/** The place nearest point (`x`, `y`): on the line it's in or nearest, between
 * the characters it's nearest. Null on a page with no text. */
export function hit(lines: readonly Line[], x: number, y: number): Pos | null {
  let best = -1;
  let bestDistance = Infinity;
  lines.forEach((l, i) => {
    // How far off the line's box it is: up and down counts most, so a line
    // beside it wins over one above it.
    const dy = y < l.y0 ? l.y0 - y : y > l.y1 ? y - l.y1 : 0;
    const dx = x < l.x0 ? l.x0 - x : x > l.x1 ? x - l.x1 : 0;
    const d = dy * 4 + dx;
    if (d < bestDistance) {
      bestDistance = d;
      best = i;
    }
  });
  if (best < 0) return null;
  const l = lines[best];
  // Before the first character whose middle is right of x.
  let char = 0;
  while (char < chars(l) && middle(l, char) < x) char++;
  return { line: best, char };
}

/** Where character `i` of `l` ends: where the next starts, or the line's end. */
function end(l: Line, i: number): number {
  return i + 1 < chars(l) ? l.xs[i + 1] : l.x1;
}

function middle(l: Line, i: number): number {
  return (l.xs[i] + end(l, i)) / 2;
}

function before(a: Pos, b: Pos): boolean {
  return a.line < b.line || (a.line === b.line && a.char <= b.char);
}

/** A selection's ends, first first. */
export function ordered(s: Selection): [Pos, Pos] {
  return before(s.anchor, s.focus) ? [s.anchor, s.focus] : [s.focus, s.anchor];
}

/** Whether nothing is selected. */
export function isEmpty(s: Selection | null): boolean {
  if (!s) return true;
  const [a, b] = ordered(s);
  return a.line === b.line && a.char === b.char;
}

/** Each line's part of `s`: which line, and its characters from `from` to `to`. */
function parts(lines: readonly Line[], s: Selection): { line: number; from: number; to: number }[] {
  const [a, b] = ordered(s);
  const out: { line: number; from: number; to: number }[] = [];
  for (let i = a.line; i <= b.line && i < lines.length; i++) {
    const from = i === a.line ? a.char : 0;
    const to = i === b.line ? b.char : chars(lines[i]);
    if (to > from) out.push({ line: i, from, to });
  }
  return out;
}

/** The text selected: its lines' parts, a line to a line. */
export function selectedText(lines: readonly Line[], s: Selection | null): string {
  if (!s) return "";
  return parts(lines, s)
    .map(({ line, from, to }) => Array.from(lines[line].text).slice(from, to).join(""))
    .join("\n");
}

/** The boxes that show `s`: one for each line's part. */
export function boxes(lines: readonly Line[], s: Selection | null): Box[] {
  if (!s) return [];
  return parts(lines, s).map(({ line, from, to }) => {
    const l = lines[line];
    return { x0: l.xs[from], y0: l.y0, x1: end(l, to - 1), y1: l.y1 };
  });
}

/** Text that isn't letters or digits, and case, aside: what's compared when
 * finding text a link names or a search asks for, so a line break or a curly
 * quote doesn't hide it. */
export function fold(c: string): string {
  return /[\p{L}\p{N}]/u.test(c) ? c.toLowerCase() : "";
}

/** `text` folded: what's looked for. */
export function folded(text: string): string {
  return Array.from(text).map(fold).join("");
}

/** Where `wanted` comes in `text`, each after the last ends: the same count on a
 * page's lines and in its stored text, so the nth of one is the nth of the other. */
export function occurrences(text: string, wanted: string): number[] {
  const out: number[] = [];
  if (!wanted) return out;
  for (let i = text.indexOf(wanted); i >= 0; i = text.indexOf(wanted, i + wanted.length)) out.push(i);
  return out;
}

/** Where `text` is on the page, as a selection, if it's there: the first place
 * its letters and digits come in order, across lines too, or the `nth` (from
 * 0) such place. */
export function find(lines: readonly Line[], text: string, nth = 0): Selection | null {
  const wanted = folded(text);
  if (!wanted) return null;
  // The page's letters and digits, each with where it is.
  let page = "";
  const at: Pos[] = [];
  lines.forEach((l, line) => {
    Array.from(l.text).forEach((c, char) => {
      const f = fold(c);
      // One place for each UTF-16 unit, as indexOf counts.
      page += f;
      for (let k = 0; k < f.length; k++) at.push({ line, char });
    });
  });
  const i = occurrences(page, wanted)[nth];
  if (i === undefined) return null;
  const first = at[i];
  const last = at[i + wanted.length - 1];
  return { anchor: first, focus: { line: last.line, char: last.char + 1 } };
}
