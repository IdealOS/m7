// Where cells are drawn and what's drawn in them, and where the keyboard goes among them.

import { type Area, COLUMNS, letters, nameOf, type Place, placeOf, ROWS } from "./address.ts";
import { blocksOf } from "./blocks.ts";
import { FUNCTIONS } from "./functions.ts";
import { before, extent, lineOf, type Look, lookOf, type Sheet, shown, type Side, SIDES, WIDTH } from "./sheet.ts";
import { isFault, type Scalar } from "./values.ts";
import { wrapped } from "./wrap.ts";

/** A row's height, in px, and what each line of text after the first adds to it. */
export const ROW = 24;
export const LINE = 17;
/** The room beside a cell's text. */
const PAD = 5;
export const SIZE = 13;
/** About how wide a digit is, and the widest that letters come to on average. */
const DIGIT = 7.6;
const LETTER = 8;

/** Where each column starts, and after the last, where it ends. `live` is one being dragged wider. */
export function edgesOf(widths: ReadonlyMap<string, number>, live?: { readonly col: number; readonly w: number } | null): number[] {
  const out = [0];
  for (let c = 0; c < COLUMNS; c++) out.push(out[c]! + (live?.col === c ? live.w : (widths.get(letters(c)) ?? WIDTH)));
  return out;
}
/** The column at `x`: the first or last if it's off that side. */
export function colAt(edges: readonly number[], x: number): number {
  let [low, high] = [0, COLUMNS - 1];
  while (low < high) {
    const mid = (low + high + 1) >> 1;
    if (edges[mid]! <= x) low = mid;
    else high = mid - 1;
  }
  return low;
}
/** The rows in sight, one under another. */
export interface Rows {
  readonly count: number;
  /** The row that's `i` down: the first or last if that's off the end. */
  at(i: number): number;
  /** How far down row `row` is, or if it's hidden, the next that isn't. */
  place(row: number): number;
  /** Where the one that's `i` down starts, in px, and after the last, where it ends. */
  top(i: number): number;
  /** How far down the row at `y` is: the first or last if it's off that end. */
  down(y: number): number;
}
/** The rows `all` names, first to last, of which those in `tall` aren't the usual height. */
export function rowsOf(all: readonly number[], tall: ReadonlyMap<number, number> = new Map()): Rows {
  const clamp = (i: number) => Math.max(0, Math.min(all.length - 1, i));
  const order = { count: all.length, at: (i: number) => all[clamp(i)]!, place: (row: number) => before(all, row) };
  if (!tall.size) return { ...order, top: (i) => i * ROW, down: (y) => clamp(Math.floor(y / ROW)) };
  const tops = [0];
  for (const row of all) tops.push(tops.at(-1)! + (tall.get(row) ?? ROW));
  return { ...order, top: (i) => tops[i]!, down: (y) => clamp(before(tops, y + 1e-6) - 1) };
}
const ALL_ROWS = Array.from({ length: ROWS }, (_, r) => r);
export const ALL: Rows = { ...rowsOf(ALL_ROWS), place: (row) => row };
export function without(hidden: ReadonlySet<number>, tall: ReadonlyMap<number, number> = new Map()): Rows {
  if (hidden.size && hidden.size < ROWS) return rowsOf(ALL_ROWS.filter((r) => !hidden.has(r)), tall);
  return tall.size ? rowsOf(ALL_ROWS, tall) : ALL;
}

/** The lines the text of a cell goes on, or null if it isn't to be wrapped. */
function linesOf(v: Scalar, look: Look | undefined, w: number): string[] | null {
  return look?.wrap && typeof v === "string" && v ? wrapped(v, w - 2 * PAD, look.bold) : null;
}
/** How many lines of text go in a cell `h` tall. The last can have less room under it than
 * usual: Excel's rows for two lines are 40 px. */
const linesIn = (h: number): number => Math.max(1, Math.floor((h - ROW + 3) / LINE) + 1);
/** How tall each row is that isn't the usual height: as it's set, or as its text needs. */
export function tallOf(s: Sheet, value: (name: string) => Scalar, edges: readonly number[]): Map<number, number> {
  const out = new Map([...s.heights].map(([name, h]) => [Number(name) - 1, h] as const));
  const isSet = (row: number) => s.heights.has(String(row + 1));
  const blocks = blocksOf(s.merged);
  const over: [Area, number][] = [];
  // Cells are looked through only if a column of them wraps.
  const inColumns = [...s.columns.values()].some((l) => l.wrap) ? [...s.cells.keys()].filter((name) => !s.looks.has(name)) : [];
  for (const name of [...s.looks.keys(), ...inColumns]) {
    const look = lookOf(s, name);
    if (!look?.wrap || !s.cells.has(name)) continue;
    const { row, col } = placeOf(name)!;
    const block = blocks.at(row, col);
    if (!block && isSet(row)) continue;
    if (block && (block.top !== row || block.left !== col)) continue;
    const lines = linesOf(value(name), look, edges[(block?.right ?? col) + 1]! - edges[col]!)?.length ?? 1;
    const h = ROW + (lines - 1) * LINE;
    if (block && block.bottom > row) over.push([block, h]);
    else if (!isSet(row) && h > (out.get(row) ?? ROW)) out.set(row, h);
  }
  // What's over several rows has the last of them that isn't set be taller, if they aren't enough.
  for (const [{ top, bottom }, h] of over) {
    let room = 0;
    for (let r = top; r <= bottom; r++) room += out.get(r) ?? ROW;
    let last = bottom;
    while (last > top && isSet(last)) last--;
    if (h > room && !isSet(last)) out.set(last, (out.get(last) ?? ROW) + h - room);
  }
  return out;
}
/** Those of `a`'s rows that are in sight. */
export const rowsIn = (rows: Rows, a: Area): number[] => Array.from({ length: rows.place(a.bottom + 1) - rows.place(a.top) }, (_, i) => rows.at(rows.place(a.top) + i));

export const rowAt = (y: number, rows = ALL): number => rows.at(rows.down(y));
export const boxOf = (edges: readonly number[], a: Area, rows = ALL) => {
  const top = rows.top(rows.place(a.top));
  return { x: edges[a.left]!, y: top, w: edges[a.right + 1]! - edges[a.left]!, h: rows.top(rows.place(a.bottom + 1)) - top };
};

/** The cells to have ready for a view at `x`, `y` in a window this large: more than it
 * shows, and the same ones until it's moved a good way, so scrolling seldom makes any. Its
 * rows are by how far down they are. */
export function around(edges: readonly number[], x: number, y: number, w: number, h: number, seen = ALL): Area {
  const [rows, cols] = [16, 4];
  const top = Math.max(0, Math.floor(seen.down(y) / rows) - 1) * rows;
  const left = Math.max(0, Math.floor(colAt(edges, x) / cols) - 1) * cols;
  const bottom = (Math.ceil((seen.down(y + h) + 1) / rows) + 1) * rows - 1;
  const right = (Math.floor(colAt(edges, x + w) / cols) + 2) * cols - 1;
  return { top, left, bottom: Math.min(seen.count - 1, bottom), right: Math.min(COLUMNS - 1, right) };
}

interface Box {
  readonly x: number;
  readonly y: number;
  readonly w: number;
  readonly h: number;
}
/** Which parts of a chart a pane has: what's drawn, where the chart `is`, and what hears the mouse,
 * where it `was` before a drag that's going on. `past` is where what's kept in view ends. */
export function partsOn(p: { top: boolean; left: boolean }, past: { x: number; y: number }, is: Box, was: Box): { drawn: boolean; held: boolean } {
  const on = (b: Box) => (p.left ? b.x < past.x : b.x + b.w > past.x) && (p.top ? b.y < past.y : b.y + b.h > past.y);
  return { drawn: on(is), held: on(was) };
}

/** Where the part that scrolls starts: `rows` down and `cols` across, after those kept in view. */
export interface Kept {
  readonly rows: number;
  readonly cols: number;
}
/** What's kept in view of the first `rows` and `cols` in a window this large: no more than
 * leaves some room for the rest to scroll in. */
export function keptOf(edges: readonly number[], rows: number, cols: number, room: { readonly width: number; readonly height: number }, seen = ALL): Kept {
  const [w, h] = [room.width * 0.8 - 240, room.height - 340];
  let across = 0;
  while (across < cols && edges[across + 1]! <= w) across++;
  let down = 0;
  while (down < seen.place(rows) && seen.top(down + 1) <= h) down++;
  return { rows: down, cols: across };
}
/** The part of `a`, as `around` has it, that one pane draws: of the rows, those `kept` or
 * those that scroll, and the same of the columns. It may have nothing in it. */
export const paneOf = (a: Area, k: Kept, top: boolean, left: boolean): Area => ({
  ...(top ? { top: 0, bottom: k.rows - 1 } : { top: Math.max(a.top, k.rows), bottom: a.bottom }),
  ...(left ? { left: 0, right: k.cols - 1 } : { left: Math.max(a.left, k.cols), right: a.right }),
});

/** Something drawn for a cell: its fill, a line at its side, or a line of its text. */
export interface Drawn {
  readonly key: string;
  readonly text: string | null;
  readonly x: number;
  readonly y: number;
  readonly w: number;
  readonly h: number;
  readonly color: string;
  readonly align: "left" | "center" | "right";
  readonly bold: boolean;
  readonly italic: boolean;
  /** The only part of it that's seen, if it's drawn in several colours: one over each
   * part. */
  readonly part?: { readonly x: number; readonly w: number };
}

/** Black or white, whichever reads better on `fill`. */
export function inkOn(fill: string): string {
  const [r, g, b] = [1, 3, 5].map((i) => parseInt(fill.slice(i, i + 2), 16)) as [number, number, number];
  return r * 0.299 + g * 0.587 + b * 0.114 > 140 ? "#1f2328" : "#ffffff";
}

/** Where the line at a side of a cell is: on the edge, over the faint one that's there. */
function sideOf({ width, color = "$text" }: ReturnType<typeof lineOf>, side: Side, x: number, y: number, w: number, h: number) {
  const before = Math.floor(width / 2);
  const [left, top] = [Math.max(0, x - before + (side === "right" ? w : 0)), Math.max(0, y - before + (side === "bottom" ? h : 0))];
  return side === "top" || side === "bottom" ? { x: left, y: top, w: w + width, h: width, color } : { x: left, y: top, w: width, h: h + width, color };
}

/** What's drawn for the cells in `a`, as `around` has it: fills first, then lines, then text over them. Text runs on over
 * empty cells after it, and a number too wide for its cell is `####`, not cut short. None
 * is drawn under `field`, where a cell is being typed in, as far as `to`. Merged cells are
 * drawn as one, all of it if any is in `a`, over the faint lines there. */
export function drawn(s: Sheet, value: (name: string) => Scalar, edges: readonly number[], a: Area, field?: (Place & { readonly to: number }) | null, rows = ALL): Drawn[] {
  const fills: Drawn[] = [];
  const sides: Drawn[] = [];
  const texts: Drawn[] = [];
  const blocks = blocksOf(s.merged);
  const flat = { align: "left", bold: false, italic: false } as const;
  const one = (row: number, col: number, x: number, y: number, w: number, h: number, merged: boolean) => {
    const name = nameOf(row, col);
    const look: Look | undefined = lookOf(s, name);
    if (look?.fill) fills.push({ ...flat, key: `f${name}`, text: null, x, y, w: w + 1, h: h + 1, color: look.fill });
    else if (merged) fills.push({ ...flat, key: `m${name}`, text: null, x: x + 1, y: y + 1, w: w - 1, h: h - 1, color: "$surface" });
    if (!s.cells.has(name) || (field?.row === row && col >= field.col && x < field.to)) return;
    const v = value(name);
    const lines = linesOf(v, look, w)?.slice(0, linesIn(h));
    let text = shown(v, look);
    if (text === "") return;
    const align = look?.align ?? (typeof v === "number" ? "right" : typeof v === "boolean" || isFault(v) ? "center" : "left");
    const own = look?.color ?? (look?.fill ? inkOn(look.fill) : isFault(v) ? "$danger" : "$text");
    let room = w;
    /** Where it goes on in another colour, over cells that are filled otherwise. */
    const parts = [{ col, x, color: own }];
    if (typeof v === "number") {
      const fits = Math.max(1, Math.floor((w - 2 * PAD) / DIGIT));
      if (text.replace(/[.,]/g, "").length + text.replace(/[^.,]/g, "").length / 2 > fits) text = "#".repeat(fits);
    } else if (align === "left" && !lines && !merged) {
      const wants = text.length * LETTER + 2 * PAD;
      for (let c = col + 1; room < wants && c < COLUMNS && !s.cells.has(nameOf(row, c)) && !blocks.at(row, c) && !(field?.row === row && field.col === c); c++) {
        const fill = lookOf(s, nameOf(row, c))?.fill;
        const color = look?.color ?? (fill ? inkOn(fill) : "$text");
        if (color !== parts.at(-1)!.color) parts.push({ col: c, x: edges[c]!, color });
        room += edges[c + 1]! - edges[c]!;
      }
    }
    (lines ?? [text.replace(/\s*\n\s*/g, " ")]).forEach((text, n) => {
      if (!text) return;
      const all = { key: n ? `t${name}:${n}` : `t${name}`, text, x: x + PAD, y: y + n * LINE + Math.min(0, h - ROW) / 2, h: ROW, w: Math.max(1, room - 2 * PAD), color: own, align, bold: look?.bold ?? false, italic: look?.italic ?? false };
      if (parts.length === 1) return void texts.push(all);
      parts.forEach((p, i) => texts.push({ ...all, key: `${all.key}@${p.col}`, color: p.color, part: { x: p.x, w: (parts[i + 1]?.x ?? x + room) - p.x } }));
    });
  };
  for (let i = a.top; i <= a.bottom; i++) {
    const row = rows.at(i);
    for (let col = a.left; col <= a.right; col++) {
      const name = nameOf(row, col);
      const look = lookOf(s, name);
      const block = blocks.at(row, col);
      const [x, y] = [edges[col]!, rows.top(i)];
      const [w, h] = [edges[col + 1]! - x, rows.top(i + 1) - y];
      // Of those round merged cells, only the ones at the edges of them all show.
      const edge = block && { top: row === block.top, right: col === block.right, bottom: row === block.bottom, left: col === block.left };
      if (look) for (const side of SIDES) if (look[side] && edge?.[side] !== false) sides.push({ ...flat, ...sideOf(lineOf(look[side]), side, x, y, w, h), key: `${side[0]!.toUpperCase()}${name}`, text: null });
      if (!block) one(row, col, x, y, w, h, false);
    }
  }
  for (const b of blocks.all) {
    const [first, last] = [rows.place(b.top), rows.place(b.bottom + 1) - 1];
    if (last < first || first > a.bottom || last < a.top || b.left > a.right || b.right < a.left) continue;
    const { x, y, w, h } = boxOf(edges, b, rows);
    one(b.top, b.left, x, y, w, h, true);
  }
  return [...fills, ...sides, ...texts];
}

// --- Getting about ------------------------------------------------------------------------

export const onSheet = (p: Place): Place => ({ row: Math.max(0, Math.min(ROWS - 1, p.row)), col: Math.max(0, Math.min(COLUMNS - 1, p.col)) });

/** Where Command and an arrow go from `p`: the end of the cells filled that way, or if the
 * next is empty, the next that isn't, or the edge. */
export function jump(cells: ReadonlyMap<string, unknown>, p: Place, rows: number, cols: number, seen = ALL): Place {
  const next = (q: Place): Place => ({ row: rows ? (seen.place(q.row) + rows < 0 || seen.place(q.row) + rows >= seen.count ? -1 : seen.at(seen.place(q.row) + rows)) : q.row, col: q.col + cols });
  const on = (q: Place) => q.row >= 0 && q.col >= 0 && q.row < ROWS && q.col < COLUMNS;
  const has = (q: Place) => cells.has(nameOf(q.row, q.col));
  let at = p;
  if (!on(next(at))) return at;
  const along = has(at) && has(next(at));
  at = next(at);
  while (on(next(at)) && (along ? has(next(at)) : !has(at))) at = next(at);
  return at;
}

/** `a` without the rows and columns past what's in the sheet, if it goes on to an edge: a
 * whole column is as far as it's used. `more` keeps that many rows and columns past. */
export function within(s: Sheet, a: Area, more = 0): Area {
  if (a.bottom < ROWS - 1 && a.right < COLUMNS - 1) return a;
  const used = extent(s);
  return {
    ...a,
    bottom: a.bottom < ROWS - 1 || a.top === a.bottom ? a.bottom : Math.min(a.bottom, Math.max(used.bottom + more, a.top)),
    right: a.right < COLUMNS - 1 || a.left === a.right ? a.right : Math.min(a.right, Math.max(used.right + more, a.left)),
  };
}

/** The numbers next to `p` that a total put there is likely of: those above it, or if
 * there are none, those before it. */
export function toSum(value: (name: string) => Scalar, p: Place): Area | null {
  const isNumber = (row: number, col: number) => row >= 0 && col >= 0 && typeof value(nameOf(row, col)) === "number";
  let top = p.row;
  while (isNumber(top - 1, p.col)) top--;
  if (top < p.row) return { top, bottom: p.row - 1, left: p.col, right: p.col };
  let left = p.col;
  while (isNumber(p.row, left - 1)) left--;
  return left < p.col ? { top: p.row, bottom: p.row, left, right: p.col - 1 } : null;
}

/** Whether a cell clicked while `draft` is typed goes into it: it's a formula that wants
 * one next. */
export const wantsCell = (draft: string): boolean => /^=(?:.*[=(,+\-*/^&<>:;])?\s*$/s.test(draft) && draft.split('"').length % 2 === 1;

/** How the function being typed at the end of `draft` is used, if it's in one. */
export function usageFor(draft: string): string | null {
  if (!draft.startsWith("=")) return null;
  const open: string[] = [];
  for (const m of draft.matchAll(/"[^"]*"?|([A-Za-z][A-Za-z0-9.]*)?\(|\)/g)) {
    if (m[0] === ")") open.pop();
    else if (m[0].endsWith("(") && !m[0].startsWith('"')) open.push((m[1] ?? "").toUpperCase());
  }
  const name = open.findLast((n) => FUNCTIONS.has(n));
  return name === undefined ? null : FUNCTIONS.get(name)!.usage;
}

/** What the numbers in `names` add up to, and how many cells have anything. */
export function summed(value: (name: string) => Scalar, names: readonly string[]): { sum: number; numbers: number; count: number } {
  let [sum, numbers] = [0, 0];
  for (const n of names) {
    const v = value(n);
    if (typeof v !== "number") continue;
    sum += v;
    numbers++;
  }
  return { sum, numbers, count: names.length };
}
