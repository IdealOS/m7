// A sheet: what's in its cells, how they look, how wide its columns are, and what stays in
// view as it scrolls, each by its name. An edit is a `Change`: for each thing it changes, what was there and what is now.
// That's what's saved, and what undoing puts back.

import { type Area, areaName, areaOf, columnOf, COLUMNS, holds, letters, nameOf, type Place, placeOf, ROWS, sizeOf } from "./address.ts";
import { blocksOf, entryOf, inside, meets, readMerged } from "./blocks.ts";
import { type Cell, isFormula } from "./calc.ts";
import { type Kind, KINDS } from "./chart.ts";
import { copied, type Ref, rewritten, type Target } from "./formula.ts";
import { asTyped, dateText, type Fault, type Format, grouped, isFault, plain, type Scalar, textOf } from "./values.ts";

/** How a cell looks. What it doesn't say is as usual. */
export interface Look {
  readonly bold?: true;
  readonly italic?: true;
  readonly align?: "left" | "center" | "right";
  /** Its text goes on as many lines as it needs, and its row is as tall. */
  readonly wrap?: true;
  /** `#rrggbb` */
  readonly color?: string;
  readonly fill?: string;
  readonly format?: Format;
  /** What a sum of money is in. */
  readonly symbol?: string;
  /** How many digits come after the point. */
  readonly places?: number;
  /** The lines round it: how thick, and in what colour if that's not the text's usual one:
   * `2` or `1 #rrggbb`. One between two cells is either's. */
  readonly top?: string;
  readonly right?: string;
  readonly bottom?: string;
  readonly left?: string;
}
export const SIDES = ["top", "right", "bottom", "left"] as const;
export type Side = (typeof SIDES)[number];
const LINE = /^[1-3](?: #[0-9a-f]{6})?$/i;
export const lineOf = (line: string): { readonly width: number; readonly color: string | undefined } => ({ width: Number(line[0]), color: line.slice(2) || undefined });
export interface Sheet {
  readonly cells: Map<string, Cell>;
  /** Those that aren't as their columns are. One that's plain in a column that isn't has
   * an empty look. */
  readonly looks: Map<string, Look>;
  /** How whole columns look, by their letters. */
  readonly columns: Map<string, Look>;
  /** Columns that aren't the usual width, by their letters. */
  readonly widths: Map<string, number>;
  /** How tall rows are that don't go by their text, by their numbers: `7` is row 7. */
  readonly heights: Map<string, number>;
  /** How many `rows` and `cols`, from the first, stay in view while the rest scroll. */
  readonly frozen: Map<string, number>;
  /** The last cell of each block that's merged, by its first (see blocks.ts). */
  readonly merged: Map<string, string>;
  /** Those over its cells, by their ids. */
  readonly charts: Map<string, Chart>;
}
/** A chart of some cells (see charts.ts), which lies over others. */
export interface Chart {
  readonly kind: Kind;
  /** `A3:C10` */
  readonly of: string;
  /** The cell its top left is in, and how far into it that is. */
  readonly at: string;
  readonly x: number;
  readonly y: number;
  readonly w: number;
  readonly h: number;
  /** In place of the one it'd have. Empty for none. */
  readonly title?: string;
}
export const SMALLEST = { w: 160, h: 120 } as const;
export const LARGEST = 2000;
export const PARTS = ["cells", "looks", "columns", "widths", "heights", "frozen", "merged", "charts"] as const;
export type Part = (typeof PARTS)[number];
export type Was = Cell | Look | Chart | undefined;
export type Change = { readonly [P in Part]?: ReadonlyMap<string, readonly [before: Was, after: Was]> };

export const WIDTH = 96;
export const MIN_WIDTH = 24;
export const MAX_WIDTH = 800;
export const MIN_HEIGHT = 12;
export const MAX_HEIGHT = 600;
export const MAX_PLACES = 10;

/** Something for each part of a sheet. */
export const ofParts = <T>(one: (part: Part) => T): Record<Part, T> => Object.fromEntries(PARTS.map((p) => [p, one(p)])) as Record<Part, T>;
export const empty = (): Sheet => ofParts(() => new Map()) as unknown as Sheet;
export const widthOf = (s: Sheet, col: number): number => s.widths.get(letters(col)) ?? WIDTH;
/** The cells `A3:C10` names. */
export function areaNamed(name: string): Area {
  const [from, to] = name.split(":") as [string, string?];
  return areaOf(placeOf(from)!, placeOf(to ?? from)!);
}
const lettersIn = (name: string) => name.replace(/\d+$/, "");
/** How cell `name` looks: as its column does, unless it has a look of its own. */
export const lookOf = (s: Sheet, name: string): Look | undefined => s.looks.get(name) ?? (s.columns.size ? s.columns.get(lettersIn(name)) : undefined);
/** What to keep for a cell to have `look` in a column that has `column`: nothing, if it's the same. */
const ownIn = (column: Look | undefined, look: Look | undefined): Look | undefined => (same(look ?? {}, column ?? {}) ? undefined : (look ?? {}));
const own = (s: Sheet, name: string, look: Look | undefined) => ownIn(s.columns.get(lettersIn(name)), look);
/** These cells' looks, to be put in `s`. */
export const ownLooks = (s: Sheet, looks: Iterable<readonly [string, Was]>): (readonly [string, Was])[] => [...looks].map(([name, look]) => [name, own(s, name, look as Look | undefined)] as const);

// --- Changes ----------------------------------------------------------------------------

export const same = (a: unknown, b: unknown): boolean => a === b || (typeof a === "object" && typeof b === "object" && JSON.stringify(a) === JSON.stringify(b));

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
  const done = ofParts((): string[] => []);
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
export const fields = (v: unknown): Fields => (typeof v === "object" && v !== null && !Array.isArray(v) ? (v as Fields) : {});
const COLOR = /^#[0-9a-f]{6}$/i;

function readLook(v: unknown): Look | undefined {
  const f = fields(v);
  const look: { -readonly [K in keyof Look]: Look[K] } = {};
  if (f["bold"] === true) look.bold = true;
  if (f["italic"] === true) look.italic = true;
  if (f["wrap"] === true) look.wrap = true;
  if (f["align"] === "left" || f["align"] === "center" || f["align"] === "right") look.align = f["align"];
  if (typeof f["color"] === "string" && COLOR.test(f["color"])) look.color = f["color"];
  if (typeof f["fill"] === "string" && COLOR.test(f["fill"])) look.fill = f["fill"];
  const format = f["format"];
  if (format === "number" || format === "money" || format === "percent" || format === "date") look.format = format;
  if (typeof f["symbol"] === "string") look.symbol = f["symbol"].slice(0, 4);
  if (Number.isInteger(f["places"])) look.places = Math.max(0, Math.min(MAX_PLACES, f["places"] as number));
  for (const side of SIDES) {
    const line = f[side];
    if (typeof line === "string" && LINE.test(line)) look[side] = line;
  }
  return Object.keys(look).length ? look : undefined;
}

/** The chart these fields hold, if they make one. */
export function readChart(v: unknown): Chart | undefined {
  const f = fields(v);
  const kind = KINDS.find((k) => k === f["kind"]);
  const [of, at, title] = [f["of"], f["at"], f["title"]];
  const ends = typeof of === "string" ? of.split(":").map(placeOf) : [];
  if (!kind || ends.length < 1 || ends.length > 2 || !ends.every((p) => p !== null) || typeof at !== "string" || !placeOf(at)) return undefined;
  const size = (name: string, low: number, high: number, usual: number) => (typeof f[name] === "number" && Number.isFinite(f[name]) ? Math.round(Math.max(low, Math.min(high, f[name] as number))) : usual);
  return {
    kind, of: areaName(areaOf(ends[0]!, ends.at(-1)!)), at, x: size("x", 0, MAX_WIDTH, 0), y: size("y", 0, MAX_WIDTH, 0), w: size("w", SMALLEST.w, LARGEST, 480), h: size("h", SMALLEST.h, LARGEST, 300),
    ...(typeof title === "string" ? { title: title.slice(0, 200) } : {}),
  };
}

/** The sheet these fields hold. What isn't as it should be is left out. */
export function readSheet(f: Fields): Sheet {
  const s = empty();
  for (const [name, v] of Object.entries(fields(f["cells"]))) {
    const good = typeof v === "string" || typeof v === "boolean" || (typeof v === "number" && Number.isFinite(v));
    if (good && placeOf(name)) s.cells.set(name, v as Cell);
  }
  for (const [name, v] of Object.entries(fields(f["columns"]))) {
    const look = /^[A-Z]{1,3}$/.test(name) && columnOf(name) < COLUMNS ? readLook(v) : undefined;
    if (look) s.columns.set(name, look);
  }
  for (const [name, v] of Object.entries(fields(f["looks"]))) {
    const look = placeOf(name) ? own(s, name, readLook(v)) : undefined;
    if (look) s.looks.set(name, look);
  }
  for (const [name, v] of Object.entries(fields(f["widths"]))) {
    if (/^[A-Z]{1,3}$/.test(name) && typeof v === "number" && Number.isFinite(v)) s.widths.set(name, Math.max(MIN_WIDTH, Math.min(MAX_WIDTH, v)));
  }
  for (const [name, v] of Object.entries(fields(f["heights"]))) {
    if (/^[1-9]\d{0,4}$/.test(name) && Number(name) <= ROWS && typeof v === "number" && Number.isFinite(v)) s.heights.set(name, Math.max(MIN_HEIGHT, Math.min(MAX_HEIGHT, v)));
  }
  for (const axis of ["row", "col"] as const) {
    const n = fields(f["frozen"])[KEPT[axis]];
    if (Number.isInteger(n) && (n as number) > 0) s.frozen.set(KEPT[axis], Math.min(endOf(axis) - 1, n as number));
  }
  for (const [id, v] of Object.entries(fields(f["charts"]))) {
    const chart = readChart(v);
    if (chart) s.charts.set(id, chart);
  }
  return { ...s, merged: readMerged(fields(f["merged"])) };
}
/** The fields for a sheet as it is. */
export const asData = (s: Sheet): Fields => Object.fromEntries(PARTS.map((p) => [p, Object.fromEntries(s[p])]));

/** The merge patch that saves these parts of `s` over `old`, a copy of what's saved. A
 * look's own fields are merged too, so ones that went are said to be gone. */
export function patchFor(s: Sheet, names: Record<Part, ReadonlySet<string>>, old: Sheet): Fields | null {
  const out: Fields = {};
  for (const part of PARTS) {
    const changes: Fields = {};
    for (const name of names[part]) {
      const [was, now] = [old[part].get(name), s[part].get(name)];
      if (same(was, now)) continue;
      const gone = (part === "looks" || part === "columns" || part === "charts") && was && now ? Object.fromEntries(Object.keys(was as object).filter((k) => !(k in (now as object))).map((k) => [k, null])) : null;
      changes[name] = now === undefined ? null : gone ? { ...gone, ...(now as object) } : now;
    }
    if (Object.keys(changes).length) out[part] = changes;
  }
  return Object.keys(out).length ? out : null;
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
  const look = lookOf(s, name);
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

/** What each is called in `frozen`. */
export const KEPT = { row: "rows", col: "cols" } as const;
export const frozenOf = (s: Sheet, axis: Axis): number => s.frozen.get(KEPT[axis]) ?? 0;

const endOf = (axis: Axis) => (axis === "row" ? ROWS : COLUMNS);
/** `count` rows or columns put in before `at`, or, if it's under 0, those from `at` on
 * looked through and taken out, but for the ones in `keep`, first to last. */
export interface Lines {
  readonly axis: Axis;
  readonly at: number;
  readonly count: number;
  readonly keep?: readonly number[];
}
/** How many of `all`, first to last, are before `n`. */
export function before(all: readonly number[], n: number): number {
  let [low, high] = [0, all.length];
  while (low < high) {
    const mid = (low + high) >> 1;
    if (all[mid]! < n) low = mid + 1;
    else high = mid;
  }
  return low;
}
/** Where row or column `n` is after `l`: null if it's taken out. */
export const shifted = ({ at, count, keep = [] }: Lines) => (n: number): number | null => {
  if (n < at) return n;
  if (n >= at - count) return n + count + keep.length;
  const i = before(keep, n);
  return keep[i] === n ? at + i : null;
};
/** Where it is once `l` is undone. */
export const shiftedBack = ({ axis, at, count, keep = [] }: Lines) => (n: number): number | null =>
  count > 0 ? shifted({ axis, at, count: -count })(n) : n < at ? n : (keep[n - at] ?? n - count - keep.length);

/** The first and last of some rows or columns, after `l`: what's left of them if an end is
 * taken out, or null if that's nothing. */
function spanned(l: Lines): (low: number, high: number) => readonly [number, number] | null {
  const to = shifted(l);
  /** Where the next that's left is, if `n` isn't. */
  const next = (n: number) => to(n) ?? l.at + before(l.keep ?? [], n);
  return (low, high) => {
    const [first, last] = [next(low), to(high) ?? next(high) - 1];
    return first > last ? null : [first, last];
  };
}

/** What a formula names, after `l`: null if it's gone. */
export function following(l: Lines): (t: Target) => Target | null {
  const { axis } = l;
  const size = endOf(axis);
  const [to, span] = [shifted(l), spanned(l)];
  const ref = (r: Ref, n: number): Ref => ({ ...r, [axis]: n });
  return (t) => {
    if (t.kind === "cell") {
      const n = to(t.at[axis]);
      return n === null || n >= size ? null : n === t.at[axis] ? t : { ...t, at: ref(t.at, n) };
    }
    if (t.columns && axis === "row") return t;
    const [low, high] = t.from[axis] <= t.to[axis] ? [t.from, t.to] : [t.to, t.from];
    const left = span(low[axis], high[axis]);
    if (!left || left[1] >= size) return null;
    const [first, last] = left;
    return first === low[axis] && last === high[axis] ? t : { ...t, from: ref(low, first), to: ref(high, last) };
  };
}

/** Rows or columns put in or taken out, as `l` says. Cells move along, and formulas go on
 * naming the ones they did, by what `follow` makes of each. Null if something would be
 * pushed off the end. */
export function moved(s: Sheet, l: Lines, follow: (t: Target) => Target | null): Puts | null {
  const { axis, at, count } = l;
  const size = endOf(axis);
  const to = shifted(l);
  const move = (p: Place): Place | null => {
    const n = to(p[axis]);
    return n === null ? null : { ...p, [axis]: n };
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
  const cells = put(s.cells, (c) => (isFormula(c) ? rewritten(c, follow) : c));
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
  const merged = new Map<string, string | undefined>([...s.merged.keys()].map((k) => [k, undefined]));
  const span = spanned(l);
  for (const a of blocksOf(s.merged).all) {
    const now = axis === "row" ? span(a.top, a.bottom) : span(a.left, a.right);
    if (!now) continue;
    if (now[1] >= size) return null;
    const b = axis === "row" ? { ...a, top: now[0], bottom: now[1] } : { ...a, left: now[0], right: now[1] };
    const [[was], [first, last]] = [entryOf(a), entryOf(b)];
    if (first !== last) merged.set(first, last);
    // With its first line taken out, what it says is in the next.
    if (to(axis === "row" ? a.top : a.left) !== null) continue;
    const [cell, look] = [s.cells.get(was), lookOf(s, was)];
    cells.set(first, isFormula(cell) ? rewritten(cell, follow) : cell);
    looks.set(first, look);
  }
  // A chart goes along with the cell it's at, and goes when all it's of does.
  const charts = new Map<string, Chart | undefined>();
  for (const [id, c] of s.charts) {
    const a = areaNamed(c.of);
    const now = axis === "row" ? span(a.top, a.bottom) : span(a.left, a.right);
    if (now && now[1] >= size) return null;
    const at_ = placeOf(c.at)!;
    const there = to(at_[axis]);
    const place = { ...at_, [axis]: Math.min(size - 1, there ?? at + before(l.keep ?? [], at_[axis])) };
    const inTo = there === null ? (axis === "row" ? { y: 0 } : { x: 0 }) : {};
    charts.set(id, now ? { ...c, ...inTo, at: nameOf(place.row, place.col), of: areaName(axis === "row" ? { ...a, top: now[0], bottom: now[1] } : { ...a, left: now[0], right: now[1] }) } : undefined);
  }
  // Those frozen stay so, and what's put in among them, or before them, is too.
  const kept = frozenOf(s, axis);
  const still = Math.min(size - 1, count > 0 ? (at < kept ? kept + count : kept) : (to(kept) ?? at + before(l.keep ?? [], kept)));
  const frozen = kept ? [[KEPT[axis], still || undefined] as const] : [];
  if (axis === "row") {
    const heights = new Map<string, number | undefined>([...s.heights.keys()].map((k) => [k, undefined]));
    for (const [name, h] of s.heights) {
      const n = to(Number(name) - 1);
      if (n !== null && n < ROWS) heights.set(String(n + 1), h);
    }
    return { cells, looks, heights, frozen, merged, charts };
  }
  const widths = new Map<string, number | undefined>([...s.widths.keys()].map((k) => [k, undefined]));
  for (let c = 0; c < COLUMNS; c++) {
    const [w, n] = [s.widths.get(letters(c)), to(c)];
    if (w !== undefined && n !== null && n < COLUMNS) widths.set(letters(n), w);
  }
  const columns = new Map<string, Look | undefined>([...s.columns.keys()].map((k) => [k, undefined]));
  for (const [name, look] of s.columns) {
    const n = to(columnOf(name));
    if (n !== null && n < COLUMNS) columns.set(letters(n), look);
  }
  const beside = count > 0 && at > 0 ? s.columns.get(letters(at - 1)) : undefined;
  if (beside) for (let i = 0; i < count; i++) columns.set(letters(at + i), beside);
  return { cells, looks, columns, widths, frozen, merged, charts };
}

// --- Blocks of cells ----------------------------------------------------------------------

const NONE: ReadonlySet<number> = new Set();
/** Every name in `a`, but for the rows that are hidden. */
export function* namesIn(a: Area, hidden = NONE): Generator<string> {
  for (let r = a.top; r <= a.bottom; r++) if (!hidden.has(r)) for (let c = a.left; c <= a.right; c++) yield nameOf(r, c);
}
/** The names in `a` that have something in `map`, but for the rows that are hidden. */
export function usedIn(map: ReadonlyMap<string, unknown>, a: Area, hidden = NONE): string[] {
  // A few cells are looked up, however many there are in the sheet.
  if (sizeOf(a) < map.size) return [...namesIn(a, hidden)].filter((name) => map.has(name));
  return [...map.keys()].filter((name) => {
    const at = placeOf(name)!;
    return holds(a, at.row, at.col) && !hidden.has(at.row);
  });
}
/** The block all that's in the sheet fits in, from its first cell. */
export function extent(s: Sheet): Area {
  let [bottom, right] = [0, 0];
  for (const name of s.cells.keys()) {
    const at = placeOf(name)!;
    [bottom, right] = [Math.max(bottom, at.row), Math.max(right, at.col)];
  }
  return { top: 0, left: 0, bottom, right };
}

export const cleared = (s: Sheet, a: Area, hidden = NONE): Puts => ({ cells: usedIn(s.cells, a, hidden).map((n) => [n, undefined] as const) });

type Restyle = (l: Look) => { [K in keyof Look]: Look[K] | undefined };
const tidy = (look: ReturnType<Restyle>) => Object.fromEntries(Object.entries(look).filter(([, v]) => v !== undefined)) as Look;
/** Every cell of `a` that isn't hidden with its look changed by `to`. */
export const restyled = (s: Sheet, a: Area, to: Restyle, hidden = NONE): Puts => ({ looks: [...namesIn(a, hidden)].map((name) => [name, own(s, name, tidy(to(lookOf(s, name) ?? {})))] as const) });
/** The same of whole columns, `from` one to another: what's put in them later looks so too. */
export function restyledColumns(s: Sheet, from: number, last: number, to: Restyle): Puts {
  const columns = new Map<string, Look>();
  for (let c = from; c <= last; c++) columns.set(letters(c), tidy(to(s.columns.get(letters(c)) ?? {})));
  const looks = [...s.looks].flatMap(([name, look]) => {
    const column = columns.get(lettersIn(name));
    return column ? [[name, ownIn(column, tidy(to(look)))] as const] : [];
  });
  return { columns: [...columns].map(([name, look]) => [name, Object.keys(look).length ? look : undefined] as const), looks };
}

const ACROSS: Readonly<Record<Side, readonly [rows: number, cols: number, its: Side]>> = { top: [-1, 0, "bottom"], right: [0, 1, "left"], bottom: [1, 0, "top"], left: [0, -1, "right"] };
export type Lined = "all" | "outside" | "top" | "bottom" | "none";
/** `line` put round the cells of `a` in `rows`, which are those of it in sight, or taken away
 * with "none". The cell across a line no longer has one there of its own. */
export function lined(s: Sheet, a: Area, rows: readonly number[], where: Lined, line = "1"): Puts {
  const looks = new Map<string, { -readonly [K in keyof Look]: Look[K] }>();
  const put = (row: number, col: number, side: Side, to: string | undefined) => {
    if (row < 0 || col < 0 || row >= ROWS || col >= COLUMNS) return;
    const name = nameOf(row, col);
    const was = looks.get(name) ?? lookOf(s, name);
    if (!was?.[side] && !to) return;
    const { [side]: _, ...look } = was ?? {};
    looks.set(name, to ? { ...look, [side]: to } : look);
  };
  rows.forEach((row, i) => {
    for (let col = a.left; col <= a.right; col++) {
      const edge = { top: i === 0, right: col === a.right, bottom: i === rows.length - 1, left: col === a.left };
      for (const side of SIDES) {
        if (where === "outside" ? !edge[side] : where === "top" || where === "bottom" ? side !== where || !edge[side] : false) continue;
        const [down, over, its] = ACROSS[side];
        put(row + down, col + over, its, undefined);
        put(row, col, side, where === "none" ? undefined : line);
      }
    }
  });
  return { looks: ownLooks(s, looks) };
}

// --- Merging --------------------------------------------------------------------------------

/** The cells of `a` merged. What's in the first of them that has anything is kept, and the
 * rest is taken away: `lost` is how many cells had some. */
export function joined(s: Sheet, a: Area): { puts: Puts; lost: number } {
  const [first, last] = entryOf(a);
  const row = (name: string) => placeOf(name)!.row * COLUMNS + placeOf(name)!.col;
  const used = usedIn(s.cells, a).sort((x, y) => row(x) - row(y));
  const kept = used[0];
  return {
    puts: {
      cells: [...used.map((n) => [n, undefined] as const), ...(kept ? [[first, s.cells.get(kept)] as const] : [])],
      looks: kept && kept !== first ? ownLooks(s, [[first, lookOf(s, kept)]]) : [],
      merged: [...split(s, a).merged!, [first, last]],
    },
    lost: Math.max(0, used.length - 1),
  };
}
/** The blocks that some of is in `a` as separate cells again. */
export const split = (s: Sheet, a: Area): Puts => ({ merged: blocksOf(s.merged).all.filter((b) => meets(a, b)).map((b) => [entryOf(b)[0], undefined] as const) });

/** `given`, which are of the cells of `to`, with the blocks they `bring`. Any that were there
 * are separate cells again, so nothing put is out of sight. One cell brings none, and goes
 * in those there are. */
export function over(s: Sheet, given: Puts, to: Area, bring: readonly Area[] | null): Puts {
  const puts = { ...given, looks: ownLooks(s, given.looks ?? []) };
  if (bring) return { ...puts, merged: [...split(s, to).merged!, ...bring.map(entryOf)] };
  const blocks = blocksOf(s.merged);
  if (!blocks.all.length) return puts;
  const shows = (name: string) => {
    const { row, col } = placeOf(name)!;
    const b = blocks.at(row, col);
    return !b || (b.top === row && b.left === col);
  };
  return { ...puts, cells: [...(puts.cells ?? [])].filter(([name]) => shows(name)) };
}
const runs = (rows: readonly number[]) => rows.length > 0 && rows.at(-1)! - rows[0]! === rows.length - 1;
/** The blocks that pasting `from` over the `rows` of `to` brings, or null if it's one cell. */
export function brought(from: Clip, to: Area, rows: readonly number[] = rowsOfArea(to)): Area[] | null {
  const [tall, wide] = [from.rows.length, from.area.right - from.area.left + 1];
  if (tall * wide === 1) return null;
  const out: Area[] = [];
  for (const b of from.merged) {
    const [down, along, high] = [from.rows.indexOf(b.top), b.left - from.area.left, b.bottom - b.top + 1];
    for (let i = down; i + high <= rows.length; i += tall) {
      const into = rows.slice(i, i + high);
      if (!runs(into) || into.at(-1)! >= ROWS) continue;
      for (let left = to.left + along; left + b.right - b.left <= Math.min(to.right, COLUMNS - 1); left += wide) out.push({ top: into[0]!, bottom: into.at(-1)!, left, right: left + b.right - b.left });
    }
  }
  return out;
}

/** A block that's been copied: its cells as they were, and where from. */
export interface Clip {
  readonly area: Area;
  /** Its rows: those hidden when it was copied aren't. */
  readonly rows: readonly number[];
  readonly cells: ReadonlyMap<string, Cell>;
  readonly looks: ReadonlyMap<string, Look>;
  /** The merged ones all of which are in it. */
  readonly merged: readonly Area[];
  /** Whether it was cut, and not pasted yet: pasting then moves it. */
  readonly cut: boolean;
  /** What went on the clipboard, to know it by. */
  readonly text: string;
}
const rowsOfArea = (a: Area) => Array.from({ length: a.bottom - a.top + 1 }, (_, i) => a.top + i);
export function clipOf(s: Sheet, area: Area, cut: boolean, text: string, rows: readonly number[] = rowsOfArea(area)): Clip {
  const of = <T>(map: ReadonlyMap<string, T>) => new Map(usedIn(map, area).map((n) => [n, map.get(n)!]));
  const merged = blocksOf(s.merged).all.filter((b) => inside(b, area) && runs(rows.filter((r) => r >= b.top && r <= b.bottom)) && rows.includes(b.top) && rows.includes(b.bottom));
  const looks = of(s.looks);
  if (s.columns.size) {
    for (const name of namesIn(area)) {
      const look = lookOf(s, name);
      if (look) looks.set(name, look);
    }
  }
  return { area, rows, cells: of(s.cells), looks, merged, cut, text };
}

/** `from`'s cells pasted over the `rows` of `to`, again and again if it's larger. */
export function pasted(from: Clip, to: Area, rows: readonly number[] = rowsOfArea(to)): Puts {
  const { area } = from;
  const cols = area.right - area.left + 1;
  const cells: [string, Was][] = [];
  const looks: [string, Was][] = [];
  for (const [i, r] of rows.entries()) {
    if (r >= ROWS) break;
    for (let c = to.left; c <= Math.min(to.right, COLUMNS - 1); c++) {
      const [row, col] = [from.rows[i % from.rows.length]!, area.left + ((c - to.left) % cols)];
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

/** The first of the `rows` of `a` (or, across, its first column) copied over the rest. */
export function filled(s: Sheet, a: Area, across: boolean, rows: readonly number[] = rowsOfArea(a)): Puts {
  const first = clipOf(s, across ? { ...a, right: a.left } : a, false, "", across ? rows : rows.slice(0, 1));
  return over(s, pasted(first, a, rows), a, brought(first, a, rows));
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

/** Rows of text put in the rows `to` from the first column of `at`, each cell as if it were
 * typed. */
export function pastedText(s: Sheet, text: readonly (readonly string[])[], at: Area, to?: readonly number[]): Puts {
  const cells: (readonly [string, Was])[] = [];
  const looks: (readonly [string, Was])[] = [];
  const wide = Math.max(...text.map((r) => r.length));
  const over = pasteArea(text.length, wide, at);
  for (const [i, r] of (to ?? rowsOfArea(over)).entries()) {
    for (let c = over.left; c <= over.right; c++) {
      const puts = typed(s, nameOf(r, c), text[i % text.length]![(c - over.left) % wide] ?? "");
      cells.push(...(puts.cells ?? []));
      looks.push(...(puts.looks ?? []));
    }
  }
  return { cells, looks };
}
