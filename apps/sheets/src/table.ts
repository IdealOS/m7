// The table that a cell is in, putting its rows in order, and showing only some of them.
// A filter is only how a sheet is looked at here: it isn't saved, and nothing in the sheet
// changes, so a formula adds up the rows that are hidden too.

import { type Area, COLUMNS, letters, nameOf, type Place, ROWS } from "./address.ts";
import { blocksOf, entryOf, inside, meets } from "./blocks.ts";
import { isFormula } from "./calc.ts";
import { read, type Ref, rewritten, type Target } from "./formula.ts";
import { extent, type Lines, lookOf, type Puts, type Sheet, shown, shifted, shiftedBack, type Was } from "./sheet.ts";
import { asTyped, compared, isFault, type Scalar } from "./values.ts";

type Value = (name: string) => Scalar;

// --- Finding it ---------------------------------------------------------------------------

/** A table: `area` is its rows, without the heading over them or the totals under them. */
export interface Table {
  readonly area: Area;
  readonly heading: number | null;
}

/** The block of cells round `at` with nothing next to it. */
export function region(s: Sheet, at: Place): Area {
  let [top, bottom, left, right] = [at.row, at.row, at.col, at.col];
  const used = extent(s);
  const row = (r: number) => {
    for (let c = Math.max(0, left - 1); c <= Math.min(right + 1, used.right); c++) if (s.cells.has(nameOf(r, c))) return true;
    return false;
  };
  const col = (c: number) => {
    for (let r = Math.max(0, top - 1); r <= Math.min(bottom + 1, used.bottom); r++) if (s.cells.has(nameOf(r, c))) return true;
    return false;
  };
  for (let grew = true; grew; ) {
    grew = false;
    while (top > 0 && row(top - 1)) [top, grew] = [top - 1, true];
    while (bottom < used.bottom && row(bottom + 1)) [bottom, grew] = [bottom + 1, true];
    while (left > 0 && col(left - 1)) [left, grew] = [left - 1, true];
    while (right < used.right && col(right + 1)) [right, grew] = [right + 1, true];
  }
  return { top, bottom, left, right };
}

const across = (a: Area) => Array.from({ length: a.right - a.left + 1 }, (_, i) => a.left + i);

/** Whether `a`'s first row says what's in its columns: it's all text, and either there are
 * numbers and such under some of it, or it alone is bold. */
function headed(s: Sheet, value: Value, a: Area): boolean {
  if (a.top === a.bottom) return false;
  const filled = across(a).filter((c) => s.cells.has(nameOf(a.top, c)));
  const isText = (c: number) => typeof s.cells.get(nameOf(a.top, c)) === "string" && !isFormula(s.cells.get(nameOf(a.top, c)));
  if (!filled.length || !filled.every(isText)) return false;
  const bold = (row: number) => filled.every((c) => lookOf(s, nameOf(row, c))?.bold);
  if (bold(a.top) && !bold(a.top + 1)) return true;
  return filled.some((c) => {
    for (let r = a.top + 1; r <= a.bottom; r++) {
      const v = value(nameOf(r, c));
      if (v !== null && v !== "") return typeof v !== "string";
    }
    return false;
  });
}
/** Whether a row of `a` adds up those above it. */
function totals(s: Sheet, a: Area, row: number): boolean {
  return across(a).some((c) => {
    const cell = s.cells.get(nameOf(row, c));
    if (!isFormula(cell)) return false;
    try {
      return read(cell).uses.some((u) => u.sheet === undefined && u.bottom < row && u.bottom > u.top && u.top <= a.top + 1 && u.left <= a.right && u.right >= a.left);
    } catch {
      return false;
    }
  });
}

/** The table `at` is in or next to, or null if there's none. */
export function tableAt(s: Sheet, value: Value, at: Place): Table | null {
  const a = region(s, at);
  let { top, bottom } = a;
  const filled = (r: number) => across(a).filter((c) => s.cells.has(nameOf(r, c))).length;
  // A title right over the heading isn't part of it.
  while (top < bottom && filled(top) <= 1 && filled(top + 1) > 1) top++;
  const heading = headed(s, value, { ...a, top }) ? top : null;
  if (heading !== null) top++;
  while (bottom > top && totals(s, { ...a, top }, bottom)) bottom--;
  const area = { ...a, top, bottom };
  return top <= bottom && across(area).some((c) => s.cells.has(nameOf(bottom, c))) ? { area, heading } : null;
}

/** The rows to sort with `a` selected and the keyboard at `at`: those selected, or if
 * that's one row or whole columns, the table's. A row goes with all of its table. */
export function tableFor(s: Sheet, value: Value, a: Area, at: Place): Table | null {
  const columns = a.top === 0 && a.bottom === ROWS - 1;
  if (columns) {
    // The longest there is down the column.
    let best: Table | null = null;
    const length = (t: Table | null) => (t ? t.area.bottom - t.area.top : -1);
    const end = extent(s).bottom;
    for (let row = 0; row <= end; row++) {
      if (!s.cells.has(nameOf(row, at.col))) continue;
      const t = tableAt(s, value, { row, col: at.col });
      if (length(t) > length(best)) best = t;
      row = region(s, { row, col: at.col }).bottom;
    }
    return best;
  }
  const t = tableAt(s, value, at);
  if (a.top === a.bottom) return t;
  const all = region(s, at);
  const used = extent(s);
  const bottom = t && a.bottom <= all.bottom ? Math.min(a.bottom, t.area.bottom) : Math.min(a.bottom, used.bottom);
  const heading = t && t.heading !== null && a.top <= t.heading ? t.heading : null;
  const area = { top: heading === null ? a.top : heading + 1, bottom, left: Math.min(a.left, all.left), right: Math.min(Math.max(a.right, all.right), Math.max(used.right, at.col)) };
  return area.top <= area.bottom ? { area, heading } : null;
}

/** What column `col` is called: by its heading, or its letters. */
export function columnName(s: Sheet, value: Value, heading: number | null, col: number): string {
  const name = heading === null ? "" : shown(value(nameOf(heading, col)), lookOf(s, nameOf(heading, col))).trim();
  return name === "" ? `column ${letters(col)}` : `“${name}”`;
}

// --- Sorting ------------------------------------------------------------------------------

/** `rows` in the order of what they have in column `col`. Those that are as each other stay
 * as they were, and ones with nothing there, or something wrong, are last either way. */
export function ordered(value: Value, rows: readonly number[], col: number, down: boolean): number[] {
  const late = (v: Scalar) => (v === null || v === "" ? 2 : isFault(v) ? 1 : 0);
  const all = rows.map((row) => ({ row, v: value(nameOf(row, col)) }));
  all.sort((a, b) => {
    const by = late(a.v) - late(b.v);
    if (by !== 0 || isFault(a.v) || isFault(b.v) || late(a.v) > 0) return by || a.row - b.row;
    return (down ? compared(b.v, a.v) : compared(a.v, b.v)) || a.row - b.row;
  });
  return all.map((x) => x.row);
}

/** A formula of a row that's sorted from `from` to `to`. What it names in the rows of `a`
 * moves as far as it does, so `=C4*D4` stays about its own row. What it names elsewhere
 * stays: other sheets, cells outside those rows, and a block of all of them. */
function carried(text: string, from: number, to: number, a: Area, here: (sheet: string) => boolean): string {
  const inside = (r: Ref) => r.row >= a.top && r.row <= a.bottom;
  const move = (r: Ref): Ref | null => {
    if (r.fixedRow) return r;
    const row = r.row + to - from;
    return row >= 0 && row < ROWS ? { ...r, row } : null;
  };
  return rewritten(text, (t: Target) => {
    if (t.sheet !== undefined && !here(t.sheet)) return t;
    if (t.kind === "cell") {
      if (t.at.fixedRow || !inside(t.at)) return t;
      const at = move(t.at);
      return at && { ...t, at };
    }
    if (t.columns || !inside(t.from) || !inside(t.to)) return t;
    const all = Math.min(t.from.row, t.to.row) === a.top && Math.max(t.from.row, t.to.row) === a.bottom;
    if (all && t.from.fixedRow === t.to.fixedRow) return t;
    const [first, last] = [move(t.from), move(t.to)];
    return first && last && { ...t, from: first, to: last };
  });
}

/** Whether merged cells keep the rows of `a` from being put in order: a row can only take
 * along those that are all in it. */
export const held = (s: Sheet, a: Area): boolean => blocksOf(s.merged).all.some((b) => meets(a, b) && (b.top !== b.bottom || !inside(b, a)));

/** What puts the rows of `a` that are `rows` in order by column `col`. `here` is whether a
 * name is this sheet's own. */
export function sorted(s: Sheet, value: Value, a: Area, rows: readonly number[], col: number, down: boolean, here: (sheet: string) => boolean): Puts {
  const cells: [string, Was][] = [];
  const looks: [string, Was][] = [];
  const mine = blocksOf(s.merged).all.filter((b) => inside(b, a) && rows.includes(b.top));
  const merged: (readonly [string, Was])[] = mine.map((b) => [entryOf(b)[0], undefined]);
  const goes = new Map<number, number>();
  ordered(value, rows, col, down).forEach((from, i) => {
    const to = rows[i]!;
    goes.set(from, to);
    if (from === to) return;
    for (const c of across(a)) {
      const [name, source] = [nameOf(to, c), nameOf(from, c)];
      const cell = s.cells.get(source);
      cells.push([name, isFormula(cell) ? carried(cell, from, to, a, here) : cell]);
      looks.push([name, s.looks.get(source)]);
    }
  });
  for (const b of mine) merged.push(entryOf({ ...b, top: goes.get(b.top)!, bottom: goes.get(b.top)! }));
  return { cells, looks, merged };
}

// --- Filtering ----------------------------------------------------------------------------

export const HOWS = ["contains", "is", "isn’t", "is over", "is under", "is empty", "isn’t empty"] as const;
export type How = (typeof HOWS)[number];
/** Whether there's something to compare with. */
export const wants = (how: How): boolean => how !== "is empty" && how !== "isn’t empty";

export interface Condition {
  readonly id: string;
  readonly col: number;
  readonly how: How;
  /** What it's compared with, as it's typed. With none, every row passes. */
  readonly text: string;
}
export interface Filter {
  /** The first cell of the table, its heading's if it has one. */
  readonly at: Place;
  readonly heading: boolean;
  /** A row has to pass them all. */
  readonly conditions: readonly Condition[];
  /** The rows that didn't when they were last looked at. One that's edited stays in sight. */
  readonly hidden: ReadonlySet<number>;
  /** How many there were. */
  readonly of: number;
}
export const NONE: ReadonlySet<number> = new Set();

function passes(c: Condition, v: Scalar, text: string): boolean {
  const bare = v === null || v === "";
  if (!wants(c.how)) return bare === (c.how === "is empty");
  const given = c.text.trim();
  if (given === "") return true;
  const { value } = asTyped(given);
  const same = () => text.toLowerCase() === given.toLowerCase() || (typeof value === typeof v && !isFault(v) && compared(v, value) === 0);
  switch (c.how) {
    case "is":
      return same();
    case "isn’t":
      return !same();
    case "is over":
    case "is under": {
      if (bare || isFault(v) || typeof v !== typeof value) return false;
      return c.how === "is over" ? compared(v, value) > 0 : compared(v, value) < 0;
    }
    default:
      return text.toLowerCase().includes(given.toLowerCase());
  }
}

/** The filter of the table at `at` with these conditions, as its rows are now. */
export function filtered(s: Sheet, value: Value, at: Place, conditions: readonly Condition[]): Filter {
  const t = tableAt(s, value, at);
  const hidden = new Set<number>();
  if (t) {
    for (let r = t.area.top; r <= t.area.bottom; r++) {
      const passed = conditions.every((c) => {
        const name = nameOf(r, c.col);
        const v = value(name);
        return passes(c, v, shown(v, lookOf(s, name)));
      });
      if (!passed) hidden.add(r);
    }
  }
  return { at, heading: t?.heading === at.row, conditions, hidden, of: t ? t.area.bottom - t.area.top + 1 : 0 };
}

/** `f` once rows or columns are put in or taken out, or `back`, once that's undone. Null if
 * nothing's left of it. */
export function followedBy(f: Filter, l: Lines, back = false): Filter | null {
  const to = back ? shiftedBack(l) : shifted(l);
  const last = l.axis === "row" ? ROWS - 1 : COLUMNS - 1;
  const at = { ...f.at, [l.axis]: Math.min(last, to(f.at[l.axis]) ?? l.at) };
  if (l.axis === "row") return { ...f, at, hidden: new Set([...f.hidden].flatMap((r) => to(r) ?? [])) };
  const conditions = f.conditions.flatMap((c) => {
    const col = to(c.col);
    return col === null ? [] : [{ ...c, col }];
  });
  return conditions.length ? { ...f, at, conditions } : null;
}
