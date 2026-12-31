// A sheet: what's in its cells, how they look, and how wide its columns are, each by its
// name. An edit is a `Change`: for each thing it changes, what was there and what is now.
// That's what's saved, and what undoing puts back.

import { type Area, COLUMNS, holds, letters, nameOf, type Place, placeOf, ROWS } from "./address.ts";
import { type Cell, isFormula } from "./calc.ts";
import { copied, type Ref, rewritten, type Target } from "./formula.ts";
import { asTyped, dateText, type Fault, type Format, grouped, isFault, plain, type Scalar, textOf } from "./values.ts";

/** How a cell looks. What it doesn't say is as usual. */
export interface Look {
  readonly bold?: true;
  readonly italic?: true;
  readonly align?: "left" | "center" | "right";
  /** `#rrggbb` */
  readonly color?: string;
  readonly fill?: string;
  readonly format?: Format;
  /** What a sum of money is in. */
  readonly symbol?: string;
  /** How many digits come after the point. */
  readonly places?: number;
}
export interface Sheet {
  readonly cells: Map<string, Cell>;
  readonly looks: Map<string, Look>;
  /** Columns that aren't the usual width, by their letters. */
  readonly widths: Map<string, number>;
}
export const PARTS = ["cells", "looks", "widths"] as const;
export type Part = (typeof PARTS)[number];
type Was = Cell | Look | undefined;
export type Change = { readonly [P in Part]?: ReadonlyMap<string, readonly [before: Was, after: Was]> };

export const WIDTH = 96;
export const MIN_WIDTH = 24;
export const MAX_WIDTH = 800;
export const MAX_PLACES = 10;

export const empty = (): Sheet => ({ cells: new Map(), looks: new Map(), widths: new Map() });
export const widthOf = (s: Sheet, col: number): number => s.widths.get(letters(col)) ?? WIDTH;

// --- Changes ----------------------------------------------------------------------------

const same = (a: unknown, b: unknown): boolean => a === b || (typeof a === "object" && typeof b === "object" && JSON.stringify(a) === JSON.stringify(b));

/** What's to be put where. Undefined takes away what's there. */
export type Puts = { readonly [P in Part]?: Iterable<readonly [string, Was]> };
/** The change that puts `puts` in `s`, or null if it's all there already. */
export function changeOf(s: Sheet, puts: Puts): Change | null {
  const out: { [P in Part]?: Map<string, readonly [Was, Was]> } = {};
  for (const part of PARTS) {
    const changes = new Map<string, readonly [Was, Was]>();
    for (const [name, now] of puts[part] ?? []) {
      const before = s[part].get(name);
      if (same(before, now)) changes.delete(name);
      else changes.set(name, [before, now]);
    }
    if (changes.size) out[part] = changes;
  }
  return Object.keys(out).length ? out : null;
}
function set(s: Sheet, part: Part, name: string, to: Was) {
  const map = s[part] as Map<string, Was>;
  if (to === undefined) map.delete(name);
  else map.set(name, to);
}
/** Make `c` in `s`, or take it back. What's been changed since by someone else is left
 * alone. Returns what was changed, by part. */
export function make(s: Sheet, c: Change, back = false): Record<Part, string[]> {
  const done: Record<Part, string[]> = { cells: [], looks: [], widths: [] };
  for (const part of PARTS) {
    for (const [name, [before, after]] of c[part] ?? []) {
      const [from, to] = back ? [after, before] : [before, after];
      if (!same(s[part].get(name), from)) continue;
      set(s, part, name, to);
      done[part].push(name);
    }
  }
  return done;
}

// --- Reading and saving -------------------------------------------------------------------

export type Fields = Record<string, unknown>;
const fields = (v: unknown): Fields => (typeof v === "object" && v !== null && !Array.isArray(v) ? (v as Fields) : {});
const COLOR = /^#[0-9a-f]{6}$/i;

function readLook(v: unknown): Look | undefined {
  const f = fields(v);
  const look: { -readonly [K in keyof Look]: Look[K] } = {};
  if (f["bold"] === true) look.bold = true;
  if (f["italic"] === true) look.italic = true;
  if (f["align"] === "left" || f["align"] === "center" || f["align"] === "right") look.align = f["align"];
  if (typeof f["color"] === "string" && COLOR.test(f["color"])) look.color = f["color"];
  if (typeof f["fill"] === "string" && COLOR.test(f["fill"])) look.fill = f["fill"];
  const format = f["format"];
  if (format === "number" || format === "money" || format === "percent" || format === "date") look.format = format;
  if (typeof f["symbol"] === "string") look.symbol = f["symbol"].slice(0, 4);
  if (Number.isInteger(f["places"])) look.places = Math.max(0, Math.min(MAX_PLACES, f["places"] as number));
  return Object.keys(look).length ? look : undefined;
}

/** The sheet a document holds. What isn't as it should be is left out. */
export function readSheet(data: Fields): Sheet {
  const s = empty();
  const f = fields(fields(data["sheets"])["main"]);
  for (const [name, v] of Object.entries(fields(f["cells"]))) {
    const good = typeof v === "string" || typeof v === "boolean" || (typeof v === "number" && Number.isFinite(v));
    if (good && placeOf(name)) s.cells.set(name, v as Cell);
  }
  for (const [name, v] of Object.entries(fields(f["looks"]))) {
    const look = placeOf(name) ? readLook(v) : undefined;
    if (look) s.looks.set(name, look);
  }
  for (const [name, v] of Object.entries(fields(f["widths"]))) {
    if (/^[A-Z]{1,3}$/.test(name) && typeof v === "number" && Number.isFinite(v)) s.widths.set(name, Math.max(MIN_WIDTH, Math.min(MAX_WIDTH, v)));
  }
  return s;
}
/** The document's fields for a sheet as it is. */
export const asData = (s: Sheet): Fields => ({ sheets: { main: Object.fromEntries(PARTS.map((p) => [p, Object.fromEntries(s[p])])) } });

/** The merge patch that saves these parts of `s` over `old`, a copy of what's saved. A
 * look's own fields are merged too, so ones that went are said to be gone. */
export function patchFor(s: Sheet, names: Record<Part, ReadonlySet<string>>, old: Sheet): Fields | null {
  const main: Fields = {};
  for (const part of PARTS) {
    const changes: Fields = {};
    for (const name of names[part]) {
      const [was, now] = [old[part].get(name), s[part].get(name)];
      if (same(was, now)) continue;
      const gone = part === "looks" && was && now ? Object.fromEntries(Object.keys(was as Look).filter((k) => !(k in (now as Look))).map((k) => [k, null])) : null;
      changes[name] = now === undefined ? null : gone ? { ...gone, ...(now as Look) } : now;
    }
    if (Object.keys(changes).length) main[part] = changes;
  }
  return Object.keys(main).length ? { sheets: { main } } : null;
}

// --- Typing -------------------------------------------------------------------------------

/** What a cell holds, as it's typed. */
export function draftOf(c: Cell | undefined, look: Look | undefined): string {
  if (c === undefined) return "";
  if (typeof c === "boolean") return c ? "TRUE" : "FALSE";
  if (typeof c === "number") {
    if (look?.format === "date" && Number.isInteger(c)) return dateText(c);
    if (look?.format === "percent") return `${plain(Number((c * 100).toPrecision(15)))}%`;
    return String(c);
  }
  // Text that looks like something else says it's text.
  return isFormula(c) || c.startsWith("'") || typeof asTyped(c).value === "string" ? c : `'${c}`;
}
/** What `text`, typed in cell `name`, puts there. */
export function typed(s: Sheet, name: string, text: string): Puts {
  if (text.startsWith("=") && text.trim() !== "=") return { cells: [[name, closed(text.trim())]] };
  if (text.startsWith("'")) return { cells: [[name, /^'[=']/.test(text) ? text : text.slice(1)]] };
  const { value, format, symbol, places } = asTyped(text);
  if (value === null) return { cells: [[name, undefined]] };
  const cell = typeof value === "string" && value.startsWith("=") ? `'${value}` : value;
  const look = s.looks.get(name);
  // One with a format of its own keeps it.
  if (!format || look?.format) return { cells: [[name, cell]] };
  return { cells: [[name, cell]], looks: [[name, { ...look, format, ...(symbol ? { symbol } : {}), ...(places === undefined ? {} : { places }) }]] };
}
/** A formula with the brackets it left open closed: `=SUM(A1:A3` is as good as done. */
function closed(text: string): string {
  let open = 0;
  let quoted = false;
  for (const c of text) {
    if (c === '"') quoted = !quoted;
    else if (!quoted) open += c === "(" ? 1 : c === ")" ? -1 : 0;
  }
  return quoted || open <= 0 ? text : text + ")".repeat(open);
}

// --- Showing ------------------------------------------------------------------------------

/** What a cell shows: `v`, the way `look` has it. */
export function shown(v: Scalar, look: Look | undefined): string {
  if (isFault(v)) return (v as Fault).code;
  if (typeof v !== "number") return textOf(v);
  const { places } = look ?? {};
  switch (look?.format) {
    case "date":
      return dateText(v);
    case "percent":
      return `${grouped(v * 100, places ?? 0)}%`;
    case "money": {
      const t = grouped(v, places ?? 2);
      return t.startsWith("-") ? `-${look.symbol ?? "$"}${t.slice(1)}` : `${look.symbol ?? "$"}${t}`;
    }
    case "number":
      return grouped(v, places ?? 0);
    default:
      return places === undefined ? plain(v) : grouped(v, places).replaceAll(",", "");
  }
}

// --- Rows and columns ---------------------------------------------------------------------

export type Axis = "row" | "col";

/** `count` rows or columns put in before `at`, or, if it's under 0, that many taken out
 * from `at` on. Cells move along, and formulas go on naming the ones they did. Null if
 * something would be pushed off the end. */
export function moved(s: Sheet, axis: Axis, at: number, count: number): Puts | null {
  const size = axis === "row" ? ROWS : COLUMNS;
  const gone = count < 0 ? -count : 0;
  /** Where row or column `n` is after, or null if it's taken out. */
  const to = (n: number): number | null => (n < at ? n : n < at + gone ? null : n + count);
  const move = (p: Place): Place | null => {
    const n = to(p[axis]);
    return n === null ? null : { ...p, [axis]: n };
  };
  const ref = (r: Ref, n: number): Ref => ({ ...r, [axis]: n });
  const rename = (t: Target): Target | null => {
    if (t.kind === "cell") {
      const n = to(t.at[axis]);
      return n === null || n >= size ? null : n === t.at[axis] ? t : { kind: "cell", at: ref(t.at, n) };
    }
    if (t.columns && axis === "row") return t;
    const [low, high] = t.from[axis] <= t.to[axis] ? [t.from, t.to] : [t.to, t.from];
    // A block with an end taken out is what's left of it.
    const first = to(low[axis]) ?? at;
    const last = to(high[axis]) ?? at - 1;
    if (first > last || last >= size) return null;
    return first === low[axis] && last === high[axis] ? t : { ...t, from: ref(low, first), to: ref(high, last) };
  };

  const put = <T extends Cell | Look>(from: ReadonlyMap<string, T>, change: (v: T) => T): Map<string, T | undefined> | null => {
    const out = new Map<string, T | undefined>();
    for (const name of from.keys()) out.set(name, undefined);
    for (const [name, v] of from) {
      const p = move(placeOf(name)!);
      if (!p) continue;
      if (p[axis] >= size) return null;
      out.set(nameOf(p.row, p.col), change(v));
    }
    return out;
  };
  const cells = put(s.cells, (c) => (isFormula(c) ? rewritten(c, rename) : c));
  const looks = put(s.looks, (l) => l);
  if (!cells || !looks) return null;
  // A row put in looks like the one above it, so a table goes on as it was.
  if (count > 0 && at > 0) {
    for (const [name, look] of s.looks) {
      const p = placeOf(name)!;
      if (p[axis] !== at - 1) continue;
      for (let i = 0; i < count; i++) looks.set(axis === "row" ? nameOf(at + i, p.col) : nameOf(p.row, at + i), look);
    }
  }
  if (axis === "row") return { cells, looks };
  const widths = new Map<string, number | undefined>([...s.widths.keys()].map((k) => [k, undefined]));
  for (let c = 0; c < COLUMNS; c++) {
    const [w, n] = [s.widths.get(letters(c)), to(c)];
    if (w !== undefined && n !== null && n < COLUMNS) widths.set(letters(n), w);
  }
  return { cells, looks, widths };
}

// --- Blocks of cells ----------------------------------------------------------------------

/** Every name in `a`. */
export function* namesIn(a: Area): Generator<string> {
  for (let r = a.top; r <= a.bottom; r++) for (let c = a.left; c <= a.right; c++) yield nameOf(r, c);
}
/** The names in `a` that have something in `map`. */
export const usedIn = (map: ReadonlyMap<string, unknown>, a: Area): string[] =>
  [...map.keys()].filter((name) => {
    const at = placeOf(name)!;
    return holds(a, at.row, at.col);
  });
/** The block all that's in the sheet fits in, from its first cell. */
export function extent(s: Sheet): Area {
  let [bottom, right] = [0, 0];
  for (const name of s.cells.keys()) {
    const at = placeOf(name)!;
    [bottom, right] = [Math.max(bottom, at.row), Math.max(right, at.col)];
  }
  return { top: 0, left: 0, bottom, right };
}

export const cleared = (s: Sheet, a: Area): Puts => ({ cells: usedIn(s.cells, a).map((n) => [n, undefined] as const) });

/** Every cell of `a` with its look changed by `to`. */
export function restyled(s: Sheet, a: Area, to: (l: Look) => { [K in keyof Look]: Look[K] | undefined }): Puts {
  return {
    looks: [...namesIn(a)].map((name) => {
      const look = Object.fromEntries(Object.entries(to(s.looks.get(name) ?? {})).filter(([, v]) => v !== undefined)) as Look;
      return [name, Object.keys(look).length ? look : undefined] as const;
    }),
  };
}

/** A block that's been copied: its cells as they were, and where from. */
export interface Clip {
  readonly area: Area;
  readonly cells: ReadonlyMap<string, Cell>;
  readonly looks: ReadonlyMap<string, Look>;
  /** Whether it was cut, and not pasted yet: pasting then moves it. */
  readonly cut: boolean;
  /** What went on the clipboard, to know it by. */
  readonly text: string;
}
export function clipOf(s: Sheet, area: Area, cut: boolean, text: string): Clip {
  const of = <T>(map: ReadonlyMap<string, T>) => new Map(usedIn(map, area).map((n) => [n, map.get(n)!]));
  return { area, cells: of(s.cells), looks: of(s.looks), cut, text };
}

/** `from`'s cells pasted over all of `to`, again and again if it's larger. */
export function pasted(from: Clip, to: Area): Puts {
  const { area } = from;
  const [rows, cols] = [area.bottom - area.top + 1, area.right - area.left + 1];
  const cells: [string, Was][] = [];
  const looks: [string, Was][] = [];
  for (let r = to.top; r <= Math.min(to.bottom, ROWS - 1); r++) {
    for (let c = to.left; c <= Math.min(to.right, COLUMNS - 1); c++) {
      const [row, col] = [area.top + ((r - to.top) % rows), area.left + ((c - to.left) % cols)];
      const [name, source] = [nameOf(r, c), nameOf(row, col)];
      const cell = from.cells.get(source);
      cells.push([name, isFormula(cell) ? copied(cell, r - row, c - col) : cell]);
      looks.push([name, from.looks.get(source)]);
    }
  }
  return { cells, looks };
}
/** The block that pasting `rows` by `cols` cells at `at` fills: all of `at` if it goes into that evenly. */
export function pasteArea(rows: number, cols: number, at: Area): Area {
  const [h, w] = [at.bottom - at.top + 1, at.right - at.left + 1];
  const [tall, wide] = [h % rows === 0 ? h : rows, w % cols === 0 ? w : cols];
  return { top: at.top, left: at.left, bottom: Math.min(ROWS, at.top + tall) - 1, right: Math.min(COLUMNS, at.left + wide) - 1 };
}

/** What was cut put at `at`. Formulas that name cells in it, its own and the rest of the
 * sheet's, go on naming them where they are now. */
export function movedTo(s: Sheet, from: Clip, at: Place): Puts {
  const { area } = from;
  const [rows, cols] = [at.row - area.top, at.col - area.left];
  const ref = (r: Ref): Ref => ({ ...r, row: r.row + rows, col: r.col + cols });
  const within = (r: Ref) => holds(area, r.row, r.col);
  const on = (r: Ref) => r.row < ROWS && r.col < COLUMNS;
  const follow = (t: Target): Target | null => {
    if (t.kind === "cell") return !within(t.at) ? t : on(ref(t.at)) ? { kind: "cell", at: ref(t.at) } : null;
    if (t.columns || !within(t.from) || !within(t.to)) return t;
    return on(ref(t.from)) && on(ref(t.to)) ? { ...t, from: ref(t.from), to: ref(t.to) } : null;
  };
  const again = (c: Cell): Cell => (isFormula(c) ? rewritten(c, follow) : c);
  const cells: [string, Was][] = [];
  const looks: [string, Was][] = [];
  for (const [name, c] of s.cells) if (isFormula(c)) cells.push([name, again(c)]);
  // It may be back where it was, if the cut's been undone.
  for (const name of from.cells.keys()) cells.push([name, undefined]);
  for (const name of from.looks.keys()) looks.push([name, undefined]);
  for (const name of namesIn(area)) {
    const p = placeOf(name)!;
    if (!on({ ...p, row: p.row + rows, col: p.col + cols } as Ref)) continue;
    const to = nameOf(p.row + rows, p.col + cols);
    const c = from.cells.get(name);
    cells.push([to, c === undefined ? undefined : again(c)]);
    looks.push([to, from.looks.get(name)]);
  }
  return { cells, looks };
}

/** The first row of `a` (or, across, its first column) copied over the rest of it. */
export function filled(s: Sheet, a: Area, across: boolean): Puts {
  const first = across ? { ...a, right: a.left } : { ...a, bottom: a.top };
  return pasted(clipOf(s, first, false, ""), a);
}

// --- Text from elsewhere --------------------------------------------------------------------

/** `text` as rows of cells: tabs between them, and quotes round one with a tab or a line
 * in it, as spreadsheets copy. */
export function rowsOf(text: string): string[][] {
  const rows: string[][] = [[]];
  const t = text.replace(/\r\n?/g, "\n").replace(/\n$/, "");
  let i = 0;
  for (;;) {
    let cell = "";
    const end = /"(?:[^"]|"")*"(?=\t|\n|$)/y;
    end.lastIndex = i;
    const quoted = t[i] === '"' ? end.exec(t) : null;
    if (quoted) {
      cell = quoted[0].slice(1, -1).replaceAll('""', '"');
      i += quoted[0].length;
    } else {
      const plain = /[^\t\n]*/y;
      plain.lastIndex = i;
      cell = plain.exec(t)![0];
      i += cell.length;
    }
    rows.at(-1)!.push(cell);
    if (i >= t.length) return rows;
    if (t[i] === "\n") rows.push([]);
    i++;
  }
}
/** Rows of cells as text, to paste elsewhere. */
export const textOfRows = (rows: readonly (readonly string[])[]): string =>
  rows.map((r) => r.map((c) => (/[\t\n"]/.test(c) ? `"${c.replaceAll('"', '""')}"` : c)).join("\t")).join("\n");

/** Rows of text put in from the first cell of `at`, each cell as if it were typed. */
export function pastedText(s: Sheet, rows: readonly (readonly string[])[], at: Area): Puts {
  const cells: (readonly [string, Was])[] = [];
  const looks: (readonly [string, Was])[] = [];
  const wide = Math.max(...rows.map((r) => r.length));
  const to = pasteArea(rows.length, wide, at);
  for (let r = to.top; r <= to.bottom; r++) {
    for (let c = to.left; c <= to.right; c++) {
      const puts = typed(s, nameOf(r, c), rows[(r - to.top) % rows.length]![(c - to.left) % wide] ?? "");
      cells.push(...(puts.cells ?? []));
      looks.push(...(puts.looks ?? []));
    }
  }
  return { cells, looks };
}
