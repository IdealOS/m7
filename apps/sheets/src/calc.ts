// Working a sheet out. Each formula keeps what it came to until a cell it uses changes,
// so an edit costs what depends on it and not the whole sheet.
//
// A formula's cells are worked out before it, from a list of what's still to do and not
// by calling in turn, so ten thousand cells that each use the one above are no trouble.

import { type Area, holds, nameOf, type Place, placeOf, sizeOf } from "./address.ts";
import { type Around, type Block, type Formula, FormulaError, read, type Use, worked } from "./formula.ts";
import { Fault, type Scalar, serialOf } from "./values.ts";

/** What's kept for a cell: a number, a yes or no, text, or a formula from its `=` on.
 * Text that starts with `=` or `'` has a `'` before it. */
export type Cell = number | boolean | string;

export const isFormula = (c: Cell | undefined): c is `=${string}` => typeof c === "string" && c.startsWith("=");
/** What a cell that isn't a formula holds. */
export const constant = (c: Cell): number | boolean | string => (typeof c === "string" && c.startsWith("'") ? c.slice(1) : c);

/** The sheet a spreadsheet starts with, by its id. */
export const MAIN = "main";
/** A cell among all the sheets': `main!B7`. */
const keyOf = (sheet: string, name: string) => `${sheet}!${name}`;
const partsOf = (key: string): [sheet: string, name: string] => {
  const i = key.lastIndexOf("!");
  return [key.slice(0, i), key.slice(i + 1)];
};

interface Made {
  readonly formula: Formula | null;
  /** What it came to, or undefined if that's to be worked out. */
  value: Scalar | undefined;
}
/** A block on the sheet with this id. */
interface On extends Area {
  readonly on: string;
}

export class Calc {
  private readonly sheets: ReadonlyMap<string, { readonly cells: ReadonlyMap<string, Cell> }>;
  private readonly find: (name: string) => string | undefined;
  private readonly made = new Map<string, Made>();
  /** The formulas that use each cell by its name alone. */
  private readonly users = new Map<string, Set<string>>();
  /** The formulas that use a block, with each. */
  private readonly blocks = new Map<string, On[]>();
  private readonly timed = new Set<string>();
  private readonly clock: () => Date;
  private now = 0;

  /** Over `sheets`' cells, which may change: say which did with `changed`. `find` is the id
   * of the sheet with a name, if there's one. */
  constructor(sheets: ReadonlyMap<string, { readonly cells: ReadonlyMap<string, Cell> }>, find: (name: string) => string | undefined, clock: () => Date = () => new Date()) {
    this.sheets = sheets;
    this.find = find;
    this.clock = clock;
    this.again();
  }
  /** Over one sheet, on its own. */
  static one(cells: ReadonlyMap<string, Cell>, clock?: () => Date): Calc {
    return new Calc(new Map([[MAIN, { cells }]]), () => undefined, clock);
  }

  /** The sheets themselves have changed: one's new, gone, or called something else. */
  again() {
    this.now = serialOf(this.clock());
    for (const all of [this.made, this.users, this.blocks, this.timed]) all.clear();
    for (const [sheet, { cells }] of this.sheets) for (const [name, c] of cells) if (isFormula(c)) this.add(keyOf(sheet, name), c);
  }

  /** These cells of `sheet` have something else in them now. */
  changed(names: Iterable<string>, sheet = MAIN) {
    this.now = serialOf(this.clock());
    const stale = Array.from(names, (n) => keyOf(sheet, n));
    for (const key of stale) {
      this.drop(key);
      const c = this.cell(key);
      if (isFormula(c)) this.add(key, c);
    }
    this.forget([...stale, ...this.timed]);
  }

  /** What cell `name` of `sheet` comes to. */
  value(name: string, sheet = MAIN): Scalar {
    return this.valueAt(keyOf(sheet, name));
  }

  /** What `formula` would come to in a cell of its own on `sheet`. */
  tried(formula: Formula, sheet = MAIN): Scalar {
    for (const key of this.needs(formula, sheet)) this.valueAt(key);
    return worked(formula, this.around(sheet));
  }

  private cell(key: string): Cell | undefined {
    const [sheet, name] = partsOf(key);
    return this.sheets.get(sheet)?.cells.get(name);
  }
  private valueAt(key: string): Scalar {
    const made = this.made.get(key);
    if (made) {
      if (made.value === undefined) this.work(key);
      return made.value!;
    }
    const c = this.cell(key);
    return c === undefined ? null : constant(c);
  }

  /** The blocks `formula`, on `sheet`, uses, but for those on sheets there aren't. */
  private uses(formula: Formula, sheet: string): On[] {
    return formula.uses.flatMap((a: Use) => {
      const on = a.sheet === undefined ? sheet : this.find(a.sheet);
      return on === undefined ? [] : [{ ...a, on }];
    });
  }
  private add(key: string, text: string) {
    let formula: Formula | null = null;
    let value: Fault | undefined;
    try {
      formula = read(text);
    } catch (e) {
      if (!(e instanceof FormulaError)) throw e;
      value = new Fault("#ERROR!", e.message);
    }
    this.made.set(key, { formula, value });
    if (!formula) return;
    if (formula.timed) this.timed.add(key);
    const uses = this.uses(formula, partsOf(key)[0]);
    const blocks = uses.filter((a) => sizeOf(a) > 1);
    if (blocks.length) this.blocks.set(key, blocks);
    for (const a of uses) {
      if (sizeOf(a) > 1) continue;
      const used = keyOf(a.on, nameOf(a.top, a.left));
      const by = this.users.get(used);
      if (by) by.add(key);
      else this.users.set(used, new Set([key]));
    }
  }
  private drop(key: string) {
    const was = this.made.get(key);
    if (!was) return;
    this.made.delete(key);
    this.timed.delete(key);
    this.blocks.delete(key);
    for (const a of was.formula ? this.uses(was.formula, partsOf(key)[0]) : []) {
      if (sizeOf(a) > 1) continue;
      const used = keyOf(a.on, nameOf(a.top, a.left));
      const by = this.users.get(used);
      by?.delete(key);
      if (by?.size === 0) this.users.delete(used);
    }
  }

  /** Have everything that uses these cells, directly or not, worked out again. */
  private forget(keys: string[]) {
    const seen = new Set(keys);
    // A block each formula uses is looked through once: once it's stale it stays so.
    const left = new Map(this.blocks);
    for (let i = 0; i < keys.length; i++) {
      const key = keys[i]!;
      const made = this.made.get(key);
      if (made?.formula) made.value = undefined;
      const [sheet, name] = partsOf(key);
      const at = placeOf(name);
      const add = (user: string) => {
        if (seen.has(user)) return;
        seen.add(user);
        keys.push(user);
      };
      this.users.get(key)?.forEach(add);
      if (at) {
        for (const [user, areas] of left) {
          if (!areas.some((a) => a.on === sheet && holds(a, at.row, at.col))) continue;
          left.delete(user);
          add(user);
        }
      }
    }
  }

  /** The formulas that `formula`, on `sheet`, uses and that are still to be worked out. */
  private needs(formula: Formula, sheet: string): string[] {
    const out: string[] = [];
    const add = (key: string) => {
      const m = this.made.get(key);
      if (m && m.value === undefined) out.push(key);
    };
    for (const a of this.uses(formula, sheet)) {
      if (sizeOf(a) <= this.made.size) {
        for (let r = a.top; r <= a.bottom; r++) for (let c = a.left; c <= a.right; c++) add(keyOf(a.on, nameOf(r, c)));
      } else {
        for (const key of this.made.keys()) {
          const [on, name] = partsOf(key);
          if (on !== a.on) continue;
          const at = placeOf(name)!;
          if (holds(a, at.row, at.col)) add(key);
        }
      }
    }
    return out;
  }

  private work(key: string) {
    // Each waits for those after it. One that's asked for while it waits depends on itself.
    const waiting = [key];
    const open = new Set<string>();
    while (waiting.length > 0) {
      const at = waiting.at(-1)!;
      const made = this.made.get(at)!;
      if (made.value !== undefined) {
        waiting.pop();
        continue;
      }
      const [sheet] = partsOf(at);
      if (!open.has(at)) {
        open.add(at);
        const needs = this.needs(made.formula!, sheet);
        const round = needs.find((n) => open.has(n));
        if (round !== undefined) {
          // All of the ring says so, whichever of it was asked for first.
          for (const n of [...waiting.slice(waiting.lastIndexOf(round)).filter((w) => open.has(w)), at]) this.made.get(n)!.value = new Fault("#CIRCULAR!");
          continue;
        }
        if (needs.length > 0) {
          waiting.push(...needs);
          continue;
        }
      }
      waiting.pop();
      open.delete(at);
      made.value = worked(made.formula!, this.around(sheet));
    }
  }

  private around(home: string): Around {
    const on = <T>(sheet: string | undefined, then: (id: string) => T, or: (f: Fault) => T): T => {
      const id = sheet === undefined ? home : this.find(sheet);
      return id === undefined ? or(new Fault("#REF!", `There's no sheet called ${sheet}.`)) : then(id);
    };
    return {
      cell: (row, col, sheet) => on<Scalar>(sheet, (id) => this.value(nameOf(row, col), id), (f) => f),
      block: (a, sheet) => on<Block>(sheet, (id) => this.block(a, id), (f) => ({ rows: a.bottom - a.top + 1, cols: a.right - a.left + 1, at: () => f, filled: () => [f] })),
      now: this.now,
    };
  }
  private block(a: Area, sheet: string): Block {
    const value = (row: number, col: number) => this.value(nameOf(a.top + row, a.left + col), sheet);
    const [rows, cols] = [a.bottom - a.top + 1, a.right - a.left + 1];
    const cells = this.sheets.get(sheet)?.cells ?? new Map<string, Cell>();
    const self = this;
    return {
      rows,
      cols,
      at: value,
      *filled() {
        if (rows * cols <= cells.size) {
          for (let r = 0; r < rows; r++) {
            for (let c = 0; c < cols; c++) {
              const v = value(r, c);
              if (v !== null) yield v;
            }
          }
          return;
        }
        const inside = [...cells.keys()].map(placeOf).filter((at) => at !== null && holds(a, at.row, at.col)) as Place[];
        inside.sort((p, q) => p.row - q.row || p.col - q.col);
        for (const at of inside) yield self.value(nameOf(at.row, at.col), sheet);
      },
    };
  }
}
