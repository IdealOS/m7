// Working a sheet out. Each formula keeps what it came to until a cell it uses changes,
// so an edit costs what depends on it and not the whole sheet.
//
// A formula's cells are worked out before it, from a list of what's still to do and not
// by calling in turn, so ten thousand cells that each use the one above are no trouble.

import { type Area, holds, nameOf, type Place, placeOf, sizeOf } from "./address.ts";
import { type Around, type Block, type Formula, FormulaError, read, worked } from "./formula.ts";
import { Fault, type Scalar, serialOf } from "./values.ts";

/** What's kept for a cell: a number, a yes or no, text, or a formula from its `=` on.
 * Text that starts with `=` or `'` has a `'` before it. */
export type Cell = number | boolean | string;

export const isFormula = (c: Cell | undefined): c is `=${string}` => typeof c === "string" && c.startsWith("=");
/** What a cell that isn't a formula holds. */
export const constant = (c: Cell): number | boolean | string => (typeof c === "string" && c.startsWith("'") ? c.slice(1) : c);

interface Made {
  readonly formula: Formula | null;
  /** What it came to, or undefined if that's to be worked out. */
  value: Scalar | undefined;
}

export class Calc {
  private readonly cells: ReadonlyMap<string, Cell>;
  private readonly made = new Map<string, Made>();
  /** The formulas that use each cell by its name alone. */
  private readonly users = new Map<string, Set<string>>();
  /** The formulas that use a block, with each. */
  private readonly blocks = new Map<string, Area[]>();
  private readonly timed = new Set<string>();
  private readonly clock: () => Date;
  private now = 0;

  /** Over `cells`, which may change: say which did with `changed`. */
  constructor(cells: ReadonlyMap<string, Cell>, clock: () => Date = () => new Date()) {
    this.cells = cells;
    this.clock = clock;
    this.now = serialOf(clock());
    for (const [name, c] of cells) if (isFormula(c)) this.add(name, c);
  }

  /** These cells have something else in them now. */
  changed(names: Iterable<string>) {
    this.now = serialOf(this.clock());
    const stale = [...names];
    for (const name of stale) {
      this.drop(name);
      const c = this.cells.get(name);
      if (isFormula(c)) this.add(name, c);
    }
    this.forget([...stale, ...this.timed]);
  }

  /** What cell `name` comes to. */
  value(name: string): Scalar {
    const made = this.made.get(name);
    if (made) {
      if (made.value === undefined) this.work(name);
      return made.value!;
    }
    const c = this.cells.get(name);
    return c === undefined ? null : constant(c);
  }

  /** What `formula` would come to in a cell of its own. */
  tried(formula: Formula): Scalar {
    for (const name of this.needs(formula)) this.value(name);
    return worked(formula, this.around);
  }

  private add(name: string, text: string) {
    let formula: Formula | null = null;
    let value: Fault | undefined;
    try {
      formula = read(text);
    } catch (e) {
      if (!(e instanceof FormulaError)) throw e;
      value = new Fault("#ERROR!", e.message);
    }
    this.made.set(name, { formula, value });
    if (!formula) return;
    if (formula.timed) this.timed.add(name);
    const blocks = formula.uses.filter((a) => sizeOf(a) > 1);
    if (blocks.length) this.blocks.set(name, blocks);
    for (const a of formula.uses) {
      if (sizeOf(a) > 1) continue;
      const used = nameOf(a.top, a.left);
      const by = this.users.get(used);
      if (by) by.add(name);
      else this.users.set(used, new Set([name]));
    }
  }
  private drop(name: string) {
    const was = this.made.get(name);
    if (!was) return;
    this.made.delete(name);
    this.timed.delete(name);
    this.blocks.delete(name);
    for (const a of was.formula?.uses ?? []) {
      if (sizeOf(a) > 1) continue;
      const used = nameOf(a.top, a.left);
      const by = this.users.get(used);
      by?.delete(name);
      if (by?.size === 0) this.users.delete(used);
    }
  }

  /** Have everything that uses these cells, directly or not, worked out again. */
  private forget(names: string[]) {
    const seen = new Set(names);
    // A block each formula uses is looked through once: once it's stale it stays so.
    const left = new Map(this.blocks);
    for (let i = 0; i < names.length; i++) {
      const name = names[i]!;
      const made = this.made.get(name);
      if (made?.formula) made.value = undefined;
      const at = placeOf(name);
      const add = (user: string) => {
        if (seen.has(user)) return;
        seen.add(user);
        names.push(user);
      };
      this.users.get(name)?.forEach(add);
      if (at) {
        for (const [user, areas] of left) {
          if (!areas.some((a) => holds(a, at.row, at.col))) continue;
          left.delete(user);
          add(user);
        }
      }
    }
  }

  /** The formulas `name` uses that are still to be worked out. */
  private needs(formula: Formula): string[] {
    const out: string[] = [];
    const add = (name: string) => {
      const m = this.made.get(name);
      if (m && m.value === undefined) out.push(name);
    };
    for (const a of formula.uses) {
      if (sizeOf(a) <= this.made.size) {
        for (let r = a.top; r <= a.bottom; r++) for (let c = a.left; c <= a.right; c++) add(nameOf(r, c));
      } else {
        for (const name of this.made.keys()) {
          const at = placeOf(name)!;
          if (holds(a, at.row, at.col)) add(name);
        }
      }
    }
    return out;
  }

  private work(name: string) {
    // Each waits for those after it. One that's asked for while it waits depends on itself.
    const waiting = [name];
    const open = new Set<string>();
    while (waiting.length > 0) {
      const at = waiting.at(-1)!;
      const made = this.made.get(at)!;
      if (made.value !== undefined) {
        waiting.pop();
        continue;
      }
      if (!open.has(at)) {
        open.add(at);
        const needs = this.needs(made.formula!);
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
      made.value = worked(made.formula!, this.around);
    }
  }

  private get around(): Around {
    return { cell: (row, col) => this.value(nameOf(row, col)), block: (a) => this.block(a), now: this.now };
  }
  private block(a: Area): Block {
    const value = (row: number, col: number) => this.value(nameOf(a.top + row, a.left + col));
    const [rows, cols] = [a.bottom - a.top + 1, a.right - a.left + 1];
    const { cells } = this;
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
        for (const at of inside) yield self.value(nameOf(at.row, at.col));
      },
    };
  }
}
