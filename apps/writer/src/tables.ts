// Tables. What's in a cell is ordinary paragraphs, in the document's one list, each saying
// which table, row and column it's in (`cell`). A table's record has its columns and how it
// looks; its rows are only in its paragraphs. So typing in two cells on two devices merges
// as any two paragraphs do.
//
// The text area needs a table's paragraphs together, row by row, with something in every
// cell: `whole` makes them so when they come from elsewhere, and each change here keeps them
// so. An edit never joins two cells (`split`).

import type { RichTable } from "moxonkit";
import { type Cell, but, cutRuns, edit, type Fields, intern, lengthOf, newId, para, type Para, type Paras, pasted, place, PLAIN, startOf, tidy, together, totalOf } from "./model.ts";
import type { Look } from "./styles.ts";

export interface Column {
  readonly id: string;
  /** Its share of the width, to the others'. */
  readonly w: number;
}
export interface Table {
  readonly columns: readonly Column[];
  /** Its first row is a heading. */
  readonly head?: boolean;
  /** It has no lines. */
  readonly bare?: boolean;
}
export type Tables = Readonly<Record<string, Table>>;
/** Text with tables in it. */
export interface Tabled {
  readonly paras: Paras;
  readonly tables: Tables;
}
/** A change to them, and what's selected after. */
export interface Changed extends Tabled {
  readonly to: readonly [number, number];
}

/** The most cells a table may have, and columns. */
export const MOST = 2000;
export const MOST_COLUMNS = 20;

const inTable = (p: Para | undefined, table: string) => p?.cell?.table === table;
/** A paragraph for a cell with nothing in it: the same one wherever it's made. */
const filler = (cell: Cell): Para => para({ id: `${cell.table}.${cell.row}.${cell.column}`, cell });
const blank = (cell: Cell): Para => para({ cell });

/** `paras` with every table whole: its rows together, each with a paragraph in every
 * column, in order. What's in no table there is comes out of its cell. */
export function whole(paras: Paras, tables: Tables): Paras {
  if (!paras.some((p) => p.cell)) return paras;
  const rows = new Map<string, Map<string, Para[]>>();
  for (const p of paras) {
    if (!p.cell || !Object.hasOwn(tables, p.cell.table)) continue;
    let of = rows.get(p.cell.table);
    if (!of) rows.set(p.cell.table, (of = new Map()));
    const row = of.get(p.cell.row);
    if (row) row.push(p);
    else of.set(p.cell.row, [p]);
  }
  const out: Para[] = [];
  const done = new Set<string>();
  for (const p of paras) {
    if (!p.cell) out.push(p);
    else if (!rows.has(p.cell.table)) out.push(but(p, ["cell"]));
    else if (!done.has(p.cell.table)) {
      const { table } = p.cell;
      done.add(table);
      const { columns } = tables[table]!;
      for (const [row, all] of rows.get(table)!) {
        for (const [i, { id: column }] of columns.entries()) {
          const mine = all.filter((x) => x.cell!.column === column);
          // Typed in a column that was taken out elsewhere, it's in the last one.
          const lost = i === columns.length - 1 ? all.filter((x) => lengthOf(x) > 0 && !columns.some((c) => c.id === x.cell!.column)) : [];
          const cell = { table, row, column };
          out.push(...(mine.length > 0 ? mine : lost.length > 0 ? [] : [filler(cell)]), ...lost.map((x) => ({ ...x, cell })));
        }
      }
    }
  }
  // There's always somewhere to go on writing.
  if (out.at(-1)?.cell) out.push(para({ id: `${out.at(-1)!.cell!.table}.after` }));
  return out.length === paras.length && out.every((p, i) => p === paras[i]) ? paras : out;
}

/** The tables of those that `paras` has any of. */
export function used(paras: Paras, tables: Tables): Tables {
  const ids = new Set(paras.flatMap((p) => (p.cell ? [p.cell.table] : [])));
  const all = Object.entries(tables);
  return all.every(([id]) => ids.has(id)) ? tables : Object.fromEntries(all.filter(([id]) => ids.has(id)));
}

// --- Changing them ---------------------------------------------------------------------

const cells = (table: string, row: string, columns: readonly Column[]): Paras => columns.map((c) => blank({ table, row, column: c.id }));
const BOLD: Look = intern({ bold: true });

/** A new table at `at`, `rows` by `columns`, after the paragraph there or in place of an
 * empty one. Null in a cell: a table has none in it. */
export function tableAdded({ paras, tables }: Tabled, at: number, rows: number, columns: number): Changed | null {
  const [i, off] = place(paras, at);
  const p = paras[i];
  if (!p || p.cell || rows * columns > MOST || columns > MOST_COLUMNS || rows < 1 || columns < 1) return null;
  const id = newId();
  const table: Table = { columns: Array.from({ length: columns }, () => ({ id: newId(), w: 1 })), head: true };
  const made = Array.from({ length: rows }, (_, k) => cells(id, newId(), table.columns).map((q) => (k === 0 ? { ...q, end: BOLD } : q))).flat();
  // At a paragraph's start it goes before that, but never first of all: then there'd be
  // nowhere to type before it.
  const k = i > 0 && off === 0 && !paras[i - 1]!.cell ? i : i + 1;
  const rest = paras.slice(k);
  const out = [...paras.slice(0, k), ...made, ...(rest.length === 0 || rest[0]!.cell ? [para()] : []), ...rest];
  const to = startOf(out, k);
  return { paras: out, tables: { ...tables, [id]: table }, to: [to, to] };
}

/** Where paragraph `i`'s table is: its first paragraph, and the one after its last. */
function extent(paras: Paras, i: number): [number, number] {
  const { table } = paras[i]!.cell!;
  let [from, to] = [i, i + 1];
  while (inTable(paras[from - 1], table)) from--;
  while (inTable(paras[to], table)) to++;
  return [from, to];
}
const rowsOf = (paras: Paras): string[] => [...new Set(paras.map((p) => p.cell!.row))];

/** The table `from` is in, and the rows and columns of it to `to`. */
export interface Held {
  readonly table: string;
  readonly rows: readonly string[];
  readonly columns: readonly string[];
}
export function held(paras: Paras, from: number, to: number): Held | null {
  const [i, j] = [place(paras, from)[0], place(paras, to)[0]];
  const cell = paras[i]?.cell;
  if (!cell) return null;
  const all = paras.slice(i, j + 1).filter((p) => inTable(p, cell.table));
  return { table: cell.table, rows: rowsOf(all), columns: [...new Set(all.map((p) => p.cell!.column))] };
}

const caretIn = (paras: Paras, test: (c: Cell) => boolean): readonly [number, number] => {
  const at = startOf(paras, Math.max(0, paras.findIndex((p) => p.cell && test(p.cell))));
  return [at, at];
};

/** A row more, over those `on` has or under them. */
export function rowAdded({ paras, tables }: Tabled, on: Held, under: boolean): Changed | null {
  const { columns } = tables[on.table]!;
  const mine = paras.filter((p) => inTable(p, on.table));
  if ((rowsOf(mine).length + 1) * columns.length > MOST) return null;
  const is = (p: Para) => inTable(p, on.table) && on.rows.includes(p.cell!.row);
  const k = under ? paras.findLastIndex(is) + 1 : paras.findIndex(is);
  const row = newId();
  const now = paras.toSpliced(k, 0, ...cells(on.table, row, columns));
  // The caret goes to the column it was in.
  return { paras: now, tables, to: caretIn(now, (c) => c.row === row && c.column === (on.columns.length === 1 ? on.columns[0] : columns[0]!.id)) };
}
/** A column more, as wide as the one it's put beside. */
export function columnAdded({ paras, tables }: Tabled, on: Held, right: boolean): Changed | null {
  const table = tables[on.table]!;
  const mine = paras.filter((p) => inTable(p, on.table));
  if (table.columns.length >= MOST_COLUMNS || rowsOf(mine).length * (table.columns.length + 1) > MOST) return null;
  const k = right ? table.columns.findLastIndex((c) => on.columns.includes(c.id)) : table.columns.findIndex((c) => on.columns.includes(c.id));
  const beside = table.columns[k]!;
  const id = newId();
  const now = tableWith({ paras, tables }, on.table, { ...table, columns: table.columns.toSpliced(right ? k + 1 : k, 0, { id, w: beside.w }) });
  return { ...now, to: caretIn(now.paras, (c) => c.row === on.rows[0] && c.column === id) };
}
/** `table` as `to` says, new cells and all. */
function tableWith({ paras, tables }: Tabled, table: string, to: Table): Tabled {
  const now = { ...tables, [table]: to };
  const known = new Set(to.columns.map((c) => c.id));
  return { paras: whole(paras.filter((p) => !inTable(p, table) || known.has(p.cell!.column)), now), tables: now };
}
/** The columns as wide as `widths` says, for those that are still there. */
export function resized(tables: Tables, table: string, widths: readonly Column[]): Tables {
  const t = tables[table];
  if (!t || t.columns.length !== widths.length || t.columns.some((c, i) => c.id !== widths[i]!.id)) return tables;
  return { ...tables, [table]: { ...t, columns: widths.map(({ id, w }) => ({ id, w })) } };
}
/** How it looks, with `to`. */
export function restyled(tables: Tables, table: string, to: { head?: boolean; bare?: boolean; even?: boolean }): Tables {
  const t = tables[table]!;
  const [head, bare] = [to.head ?? t.head, to.bare ?? t.bare];
  const columns = to.even ? t.columns.map((c) => ({ ...c, w: 1 })) : t.columns;
  return { ...tables, [table]: { columns, ...(head ? { head: true } : {}), ...(bare ? { bare: true } : {}) } };
}
export function rowsRemoved({ paras, tables }: Tabled, on: Held): Changed {
  const all = rowsOf(paras.filter((p) => inTable(p, on.table)));
  const left = all.filter((r) => !on.rows.includes(r));
  if (left.length === 0) return tableRemoved({ paras, tables }, on);
  const now = paras.filter((p) => !inTable(p, on.table) || !on.rows.includes(p.cell!.row));
  // To the row that's now where they were, or the last.
  const next = left[Math.min(all.indexOf(on.rows[0]!), left.length - 1)];
  return { paras: now, tables, to: caretIn(now, (c) => c.table === on.table && c.row === next) };
}
export function columnsRemoved({ paras, tables }: Tabled, on: Held): Changed {
  const table = tables[on.table]!;
  const columns = table.columns.filter((c) => !on.columns.includes(c.id));
  if (columns.length === 0) return tableRemoved({ paras, tables }, on);
  const now = tableWith({ paras, tables }, on.table, { ...table, columns });
  const next = columns[Math.min(table.columns.findIndex((c) => on.columns.includes(c.id)), columns.length - 1)]!.id;
  return { ...now, to: caretIn(now.paras, (c) => c.row === on.rows[0] && c.column === next) };
}
export function tableRemoved({ paras, tables }: Tabled, on: Held): Changed {
  const k = paras.findIndex((p) => inTable(p, on.table));
  const rest = paras.filter((p) => !inTable(p, on.table));
  const now = rest.length > 0 ? rest : [para()];
  const { [on.table]: _, ...others } = tables;
  const to = k < now.length ? startOf(now, k) : totalOf(now);
  return { paras: now, tables: others, to: [to, to] };
}

/** Tab in a cell: what's in the next one, or the one before (`by` -1), selected. In the last
 * there's a new row to go to. Null if there's nowhere. */
export function tabbed(now: Tabled, at: number, by: 1 | -1): Changed | null {
  const { paras } = now;
  const [i] = place(paras, at);
  const here = paras[i]?.cell;
  if (!here) return null;
  const [from, to] = extent(paras, i);
  const same = (p: Para | undefined, c: Cell) => p?.cell?.table === c.table && p.cell.row === c.row && p.cell.column === c.column;
  let k = i;
  while (k >= from && k < to && same(paras[k], here)) k += by;
  if (k < from) return null;
  if (k >= to) {
    const [first] = now.tables[here.table]?.columns ?? [];
    return first ? rowAdded(now, { table: here.table, rows: [here.row], columns: [first.id] }, true) : null;
  }
  const cell = paras[k]!.cell!;
  let [a, b] = [k, k];
  while (same(paras[a - 1], cell)) a--;
  while (same(paras[b + 1], cell)) b++;
  return { ...now, to: [startOf(paras, a), startOf(paras, b) + lengthOf(paras[b]!)] };
}

// --- Copying ----------------------------------------------------------------------------

/** `paras` in stretches: text, or a table by its rows, each cell with its paragraphs. */
export interface Section {
  readonly paras: Paras;
  readonly table?: string;
  readonly rows?: readonly (readonly Paras[])[];
}
export function sections(paras: Paras): Section[] {
  const out: { paras: Para[]; table?: string; rows?: Para[][][] }[] = [];
  let [row, was] = ["", undefined as Para | undefined];
  for (const p of paras) {
    let last = out.at(-1);
    if (!last || last.table !== p.cell?.table) {
      out.push((last = { paras: [], ...(p.cell ? { table: p.cell.table, rows: [] } : {}) }));
      [row, was] = ["", undefined];
    }
    last.paras.push(p);
    if (p.cell && last.rows) {
      if (last.rows.length === 0 || p.cell.row !== row) last.rows.push([]);
      const cells = last.rows.at(-1)!;
      if (cells.length === 0 || !together(p, was)) cells.push([]);
      cells.at(-1)!.push(p);
      row = p.cell.row;
    }
    was = p;
  }
  return out;
}

/** What's copied: from within one cell, only what's in it. */
export function lifted(bits: Paras, tables: Tables): Tabled {
  const one = bits.every((p) => together(p, bits[0]));
  return one ? { paras: bits.map((p) => but(p, ["cell"])), tables: {} } : { paras: bits, tables: used(bits, tables) };
}

/** `bits` with ids of their own, so that a copy isn't the table it's of. */
function renewed({ paras, tables }: Tabled): Tabled {
  const ids = new Map<string, string>();
  const to = (kind: string, id: string) => ids.get(kind + id) ?? ids.set(kind + id, newId()).get(kind + id)!;
  const all = whole(paras, tables).slice(0, paras.at(-1)?.cell ? -1 : undefined);
  return {
    paras: all.map((p) => ({ ...p, id: newId(), ...(p.cell ? { cell: { table: to("t", p.cell.table), row: to(`r ${p.cell.table} `, p.cell.row), column: to(`c ${p.cell.table} `, p.cell.column) } } : {}) })),
    tables: Object.fromEntries(Object.entries(used(all, tables)).map(([id, t]) => [to("t", id), { ...t, columns: t.columns.map((c) => ({ ...c, id: to(`c ${id} `, c.id) })) }])),
  };
}

/** `bits` in place of `from` to `to`, with their tables. A table put in a cell fills the
 * cells from there on, with more rows and columns if it needs them; null if that's too many. */
export function put(now: Tabled, from: number, to: number, bits: Tabled): Changed | null {
  const parts = sections(bits.paras);
  const cell = now.paras[place(now.paras, from)[0]]?.cell;
  if (!parts.some((s) => s.rows) || (cell && parts.length > 1)) {
    const [paras, caret] = pasted(now.paras, from, to, bits.paras);
    return { paras, tables: now.tables, to: [caret, caret] };
  }
  const were = from === to ? now.paras : edit(now.paras, { at: from, remove: to - from, insert: "" }, PLAIN);
  if (cell) return filled({ paras: were, tables: now.tables }, cell, parts[0]!.rows!);
  const made = renewed(bits);
  const [i, off] = place(were, from);
  const p = were[i]!;
  const [head, tail] = p.picture ? [off > 0, off === 0] : [off > 0, off < lengthOf(p)];
  // What starts a page still does, and there's always a line before a table and after it.
  const keeps = head || p.break === true || p.section !== undefined || (made.paras[0]!.cell !== undefined && (i === 0 || were[i - 1]!.cell !== undefined));
  const first: Paras = !keeps ? [] : [p.picture && !head ? para() : { ...p, runs: p.picture ? p.runs : tidy(cutRuns(p.runs, 0, off)) }];
  const next = were[i + 1];
  const { break: _, section: _s, ...rest } = p;
  const last: Paras = tail
    ? [{ ...rest, id: keeps ? newId() : p.id, runs: p.picture ? p.runs : tidy(cutRuns(p.runs, off)) }]
    : made.paras.at(-1)!.cell && (!next || next.cell) ? [para()] : [];
  const paras = [...were.slice(0, i), ...first, ...made.paras, ...last, ...were.slice(i + 1)];
  const after = i + first.length + made.paras.length;
  const at = after < paras.length ? startOf(paras, after) : totalOf(paras);
  return { paras, tables: { ...now.tables, ...made.tables }, to: [at, at] };
}
function filled({ paras, tables }: Tabled, at: Cell, rows: readonly (readonly Paras[])[]): Changed | null {
  const table = tables[at.table]!;
  const mine = paras.filter((p) => inTable(p, at.table));
  const has = rowsOf(mine);
  const [r0, c0] = [has.indexOf(at.row), table.columns.findIndex((c) => c.id === at.column)];
  const columns = [...table.columns];
  while (columns.length < c0 + Math.max(...rows.map((r) => r.length))) columns.push({ id: newId(), w: columns.at(-1)!.w });
  while (has.length < r0 + rows.length) has.push(newId());
  if (columns.length > MOST_COLUMNS || columns.length * has.length > MOST) return null;
  const now = has.flatMap((row, r) => columns.flatMap(({ id: column }, c): Paras => {
    const cell = { table: at.table, row, column };
    const bits = rows[r - r0]?.[c - c0];
    if (bits) return bits.map((p) => ({ ...but(p, ["break", "section"]), id: newId(), cell }));
    const was = mine.filter((p) => p.cell!.row === row && p.cell!.column === column);
    return was.length > 0 ? was : [blank(cell)];
  }));
  const k = paras.findIndex((p) => inTable(p, at.table));
  const out = [...paras.slice(0, k), ...now, ...paras.slice(k + mine.length)];
  // After the last of what came.
  const [row, column] = [has[r0 + rows.length - 1], columns[c0 + rows.at(-1)!.length - 1]!.id];
  const end = out.findLastIndex((p) => inTable(p, at.table) && p.cell!.row === row && p.cell!.column === column);
  const to = startOf(out, end) + lengthOf(out[end]!);
  return { paras: out, tables: { ...tables, [at.table]: { ...table, columns } }, to: [to, to] };
}

// --- Keeping ---------------------------------------------------------------------------

const isObject = (v: unknown): v is Fields => typeof v === "object" && v !== null && !Array.isArray(v);
function readTable(v: unknown): Table | null {
  if (!isObject(v) || !Array.isArray(v.columns)) return null;
  const seen = new Set<string>();
  const columns = v.columns.flatMap((c: unknown): Column[] => {
    if (!isObject(c) || typeof c.id !== "string" || !c.id || seen.has(c.id) || seen.size >= MOST_COLUMNS) return [];
    seen.add(c.id);
    return [{ id: c.id, w: typeof c.w === "number" && c.w > 0 && c.w < 1e6 ? c.w : 1 }];
  });
  return columns.length > 0 ? { columns, ...(v.head === true ? { head: true } : {}), ...(v.bare === true ? { bare: true } : {}) } : null;
}
/** A Writing document's `tables`, `{id: table}`. */
export function readTables(v: unknown): Tables {
  if (!isObject(v)) return {};
  return Object.fromEntries(Object.entries(v).flatMap(([id, t]) => {
    const table = readTable(t);
    return table ? [[id, table] as const] : [];
  }));
}
/** The merge patch that makes `was` be `now`. Null if nothing differs. */
export function tablesPatch(was: Tables, now: Tables): Fields | null {
  const tables: Fields = {};
  for (const id of new Set([...Object.keys(was), ...Object.keys(now)])) {
    const [a, b] = [was[id], now[id]];
    if (a === b || JSON.stringify(a) === JSON.stringify(b)) continue;
    tables[id] = b ? { ...(a?.head && !b.head ? { head: null } : {}), ...(a?.bare && !b.bare ? { bare: null } : {}), ...b } : null;
  }
  return Object.keys(tables).length > 0 ? { tables } : null;
}
/** `mine`, edited here from `base`, with what `theirs`, edited elsewhere from it, changed
 * too: columns put in or taken out in both places all are. */
export function mergedTables(base: Tables, mine: Tables, theirs: Tables): Tables {
  if (theirs === base) return mine;
  const out: Record<string, Table> = { ...theirs };
  for (const [id, m] of Object.entries(mine)) {
    const [b, t] = [base[id], theirs[id]];
    // One with something still in it here stays, and `used` drops the others.
    if (!t || !b) {
      out[id] = m;
      continue;
    }
    if (m === b) continue;
    const has = (x: Table, c: Column) => x.columns.some((y) => y.id === c.id);
    const columns = m.columns.filter((c) => has(t, c) || !has(b, c)).map((c) => {
      const was = b.columns.find((y) => y.id === c.id);
      return was && was.w === c.w ? (t.columns.find((y) => y.id === c.id) ?? c) : c;
    });
    for (const [i, c] of t.columns.entries()) if (!has(b, c) && !has(m, c)) columns.splice(Math.min(i, columns.length), 0, c);
    const pick = (k: "head" | "bare") => ((m[k] ?? false) === (b[k] ?? false) ? t[k] : m[k]);
    out[id] = { columns: columns.length > 0 ? columns : m.columns, ...(pick("head") ? { head: true } : {}), ...(pick("bare") ? { bare: true } : {}) };
  }
  return out;
}

/** As the text area is told of them. */
export const shownTables = (tables: Tables): Readonly<Record<string, RichTable>> =>
  Object.fromEntries(Object.entries(tables).map(([id, t]) => [id, { columns: t.columns, head: t.head === true, lines: t.bare !== true }]));

