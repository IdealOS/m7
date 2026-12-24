// Working out a board by logic alone, from what a player can see: the numbers
// opened and how many mines there are. In the order a person would try:
//
// 1. One number: all its mines are found (the rest round it are safe), or it has
//    as many closed cells as mines left (they're all mines).
// 2. Two numbers that share cells: if one needs as many more mines than the other
//    as it has cells to itself, those are all mines, and the other's own are safe.
// 3. What if: a cell that can't be a mine (or can't be safe) in any arrangement
//    that fits the numbers near it, and near the end, the count of mines.
//
// It only asks the topology for neighbors, and numbers to be the sum of the mines
// round a cell, so any shape of board works. A cell may hold more than one mine:
// what's worked out of each cell is the fewest and the most it could, and the
// rules above are the same reasoning with those in place of 0 and 1.

import type { Topology } from "./topology.ts";

const UNKNOWN = 0;
const OPEN = 1;
/** Mined, with a known number of mines. */
const MINE = 2;
/** Worked out to be safe, but not opened. */
const SAFE = 3;

/** How many cells may be left for the count of mines to be reasoned with. */
const ENDGAME = 24;

export interface Work {
  /** How many cells may be tried in answering one "what if" before giving up on it. */
  readonly tries: number;
}
/** While dealing: enough for nearly everything, and quick. */
const DEALING: Work = { tries: 400 };
/** For a hint: there's only one to find. */
const HINTING: Work = { tries: 20_000 };

export class Solver {
  readonly state: Uint8Array;
  /** The fewest and the most mines each cell could hold. An unknown cell with a
   * fewest above 0 is mined; only how many it holds is still to be found. */
  readonly least: Int8Array;
  readonly most: Int8Array;
  /** The cells worked out to be safe or mined, in order: the easiest first. */
  readonly told: number[] = [];
  private readonly topology: Topology;
  private readonly numbers: ArrayLike<number>;
  private readonly work: Work;
  /** Whether cells worked out to be safe are opened, showing their numbers. */
  private readonly opens: boolean;
  /** The most mines any cell may hold. */
  private readonly cap: number;
  /** Of each cell's neighbors: how many are unknown, the fewest and the most mines
   * those could hold together, and how many mines are in the ones that are known. */
  private readonly unknown: Int16Array;
  private readonly fewest: Int16Array;
  private readonly fullest: Int16Array;
  private readonly found: Int16Array;
  /** Cells not yet worked out, those of them that may be safe, and the mines in them all. */
  left: number;
  private unsure: number;
  minesLeft: number;
  /** The fewest and the most mines the cells not worked out could hold. */
  private leastLeft = 0;
  private mostLeft: number;
  /** Numbers to look at again by rule 1, and by rule 2. */
  private readonly first: number[] = [];
  private readonly second: number[] = [];
  private readonly waiting: Uint8Array;
  private readonly seen: Int32Array;
  private stamp = 0;

  /** `numbers` are read only for cells that are open. */
  constructor(topology: Topology, numbers: ArrayLike<number>, mines: number, opens: boolean, cap = 1, work: Work = DEALING) {
    const n = topology.count;
    this.topology = topology;
    this.numbers = numbers;
    this.work = work;
    this.opens = opens;
    this.cap = cap;
    this.state = new Uint8Array(n);
    this.unknown = new Int16Array(n);
    this.fewest = new Int16Array(n);
    this.fullest = new Int16Array(n);
    this.found = new Int16Array(n);
    this.least = new Int8Array(n);
    this.most = new Int8Array(n).fill(cap);
    this.waiting = new Uint8Array(n);
    this.seen = new Int32Array(n);
    this.left = n;
    this.unsure = n;
    this.minesLeft = mines;
    this.mostLeft = n * cap;
    for (let c = 0; c < n; c++) {
      this.unknown[c] = topology.neighbors(c).length;
      this.fullest[c] = this.unknown[c] * cap;
    }
  }

  /** `cell` is open and its number shows. In Night Garden it may have held a creature,
   * whose level is `mines`. */
  open(cell: number, mines = 0): void {
    if (this.state[cell] === OPEN) return;
    if (this.state[cell] === UNKNOWN) this.known(cell, OPEN, mines);
    this.state[cell] = OPEN;
    this.look(cell);
  }

  /** `cell`'s number has changed (its board's mines were moved). */
  look(cell: number): void {
    if (this.state[cell] !== OPEN || this.unknown[cell] === 0) return;
    if ((this.waiting[cell] & 1) === 0) {
      this.waiting[cell] |= 1;
      this.first.push(cell);
    }
    if ((this.waiting[cell] & 2) === 0) {
      this.waiting[cell] |= 2;
      this.second.push(cell);
    }
  }

  /** `cell` holds `mines`. */
  private known(cell: number, as: number, mines = 0): void {
    const [least, most] = [this.least[cell], this.most[cell]];
    this.state[cell] = as;
    this.least[cell] = this.most[cell] = mines;
    this.left--;
    if (least === 0) this.unsure--;
    this.minesLeft -= mines;
    this.leastLeft -= least;
    this.mostLeft -= most;
    for (const n of this.topology.neighbors(cell)) {
      this.unknown[n]--;
      this.fewest[n] -= least;
      this.fullest[n] -= most;
      this.found[n] += mines;
      this.look(n);
    }
  }

  /** `cell` holds at least `from` and at most `to`. Returns whether that's news. */
  private bound(cell: number, from: number, to: number): boolean {
    const [least, most] = [this.least[cell], this.most[cell]];
    const [lo, hi] = [Math.max(least, from), Math.min(most, to)];
    if (this.state[cell] !== UNKNOWN || lo > hi || (lo === least && hi === most)) return false;
    if (hi === 0) {
      this.told.push(cell);
      if (this.opens) this.open(cell);
      else this.known(cell, SAFE);
      return true;
    }
    if (least === 0 && lo > 0) this.told.push(cell);
    if (lo === hi) {
      this.known(cell, MINE, lo);
      return true;
    }
    if (least === 0 && lo > 0) this.unsure--;
    this.setBounds(cell, lo, hi);
    return true;
  }

  private setBounds(cell: number, lo: number, hi: number): void {
    const [up, down] = [lo - this.least[cell], this.most[cell] - hi];
    this.least[cell] = lo;
    this.most[cell] = hi;
    this.leastLeft += up;
    this.mostLeft -= down;
    for (const n of this.topology.neighbors(cell)) {
      this.fewest[n] += up;
      this.fullest[n] -= down;
      this.look(n);
    }
  }

  /** Drop what's only partly worked out: mines were moved among the unknown cells. */
  forget(): void {
    if (this.cap === 1) return;
    for (let c = 0; c < this.state.length; c++) {
      if (this.state[c] !== UNKNOWN || (this.least[c] === 0 && this.most[c] === this.cap)) continue;
      if (this.least[c] > 0) this.unsure++;
      this.setBounds(c, 0, this.cap);
    }
  }

  /** The mines still to find round an open cell. */
  need(cell: number): number {
    return this.numbers[cell] - this.found[cell];
  }

  /** The numbers with something still to find round them. */
  private unfinished(): number[] {
    const out: number[] = [];
    for (let c = 0; c < this.state.length; c++) if (this.state[c] === OPEN && this.unknown[c] > 0) out.push(c);
    return out;
  }

  /** Those with a cell round them that may be safe. */
  stuck(): number[] {
    return this.unfinished().filter((c) => this.topology.neighbors(c).some((n) => this.state[n] === UNKNOWN && this.least[n] === 0));
  }

  unknownRound(cell: number): number[] {
    return this.topology.neighbors(cell).filter((c) => this.state[c] === UNKNOWN);
  }

  /** Work out all that can be. Returns whether that's which cells are safe, all of them. */
  run(): boolean {
    while (this.unsure > 0) {
      if (this.single() || this.count() || this.pairs() || this.whatIf()) continue;
      return false;
    }
    return true;
  }

  single(): boolean {
    let did = false;
    while (this.first.length > 0) {
      const c = this.first.pop()!;
      this.waiting[c] &= ~1;
      if (this.unknown[c] === 0) continue;
      // How many more than the fewest, and fewer than the most, the cells round it hold.
      const more = this.need(c) - this.fewest[c];
      const fewer = this.fullest[c] - this.need(c);
      if (more >= this.cap && fewer >= this.cap) continue;
      for (const n of this.topology.neighbors(c)) {
        if (this.state[n] === UNKNOWN) did = this.bound(n, this.most[n] - fewer, this.least[n] + more) || did;
      }
    }
    return did;
  }

  private count(): boolean {
    const { minesLeft, leastLeft, mostLeft } = this;
    if (this.left === 0 || (minesLeft !== leastLeft && minesLeft !== mostLeft)) return false;
    for (let c = 0; c < this.state.length; c++) {
      if (this.state[c] !== UNKNOWN) continue;
      const n = minesLeft === leastLeft ? this.least[c] : this.most[c];
      this.bound(c, n, n);
    }
    return true;
  }

  private pairs(): boolean {
    while (this.second.length > 0) {
      const a = this.second.pop()!;
      this.waiting[a] &= ~2;
      if (this.unknown[a] === 0) continue;
      const cells = this.unknownRound(a);
      const tried = ++this.stamp;
      this.seen[a] = tried;
      for (const cell of cells) {
        for (const b of this.topology.neighbors(cell)) {
          if (this.seen[b] === tried || this.state[b] !== OPEN) continue;
          this.seen[b] = tried;
          if (this.pair(a, cells, b)) {
            // There may be more to find with `a`.
            this.look(a);
            return true;
          }
        }
      }
    }
    return false;
  }

  /** Rule 2 for the numbers `a` (with `cells` unknown round it) and `b`. */
  private pair(a: number, cells: readonly number[], b: number): boolean {
    const others = this.unknownRound(b);
    const onlyA = cells.filter((c) => !others.includes(c));
    const onlyB = others.filter((c) => !cells.includes(c));
    if (onlyA.length === 0 && onlyB.length === 0) return false;
    // Those only round `a` hold this many more than those only round `b`.
    const more = this.need(a) - this.need(b);
    const sum = (of: Int8Array, cells: readonly number[]) => cells.reduce((n, c) => n + of[c], 0);
    const [leastA, mostA, leastB, mostB] = [sum(this.least, onlyA), sum(this.most, onlyA), sum(this.least, onlyB), sum(this.most, onlyB)];
    const overA = more + mostB - leastA;
    const underA = mostA - more - leastB;
    if (overA >= this.cap && underA >= this.cap) return false;
    let did = false;
    const tellA = () => onlyA.forEach((c) => (did = this.bound(c, this.most[c] - underA, this.least[c] + overA) || did));
    const tellB = () => onlyB.forEach((c) => (did = this.bound(c, this.most[c] - overA, this.least[c] + underA) || did));
    if (more < 0) tellB();
    tellA();
    if (more >= 0) tellB();
    return did;
  }

  private whatIf(): boolean {
    const sums = this.unfinished().map((c) => ({ cells: this.unknownRound(c), need: this.need(c) }));
    if (this.left <= ENDGAME) {
      const cells: number[] = [];
      for (let c = 0; c < this.state.length; c++) if (this.state[c] === UNKNOWN) cells.push(c);
      sums.push({ cells, need: this.minesLeft });
    }
    let did = false;
    for (const group of joined(sums)) {
      const told = forced(group, this.least, this.most, this.work.tries);
      // The safe ones first.
      for (const { cell, from, to } of told.filter((t) => t.to === 0)) did = this.bound(cell, from, to) || did;
      for (const { cell, from, to } of told.filter((t) => t.to > 0)) did = this.bound(cell, from, to) || did;
    }
    return did;
  }
}

/** So many mines are among these cells. */
interface Sum {
  readonly cells: readonly number[];
  readonly need: number;
}

/** `sums` in groups that share no cells, each in an order that goes from sum to
 * neighbouring sum. */
function joined(sums: readonly Sum[]): Sum[][] {
  const by = new Map<number, number[]>();
  sums.forEach((s, i) => {
    for (const c of s.cells) {
      const at = by.get(c);
      if (at) at.push(i);
      else by.set(c, [i]);
    }
  });
  const taken = new Set<number>();
  const groups: Sum[][] = [];
  sums.forEach((_, start) => {
    if (taken.has(start)) return;
    taken.add(start);
    const group = [start];
    for (let i = 0; i < group.length; i++) {
      for (const c of sums[group[i]].cells) {
        for (const next of by.get(c)!) {
          if (taken.has(next)) continue;
          taken.add(next);
          group.push(next);
        }
      }
    }
    groups.push(group.map((i) => sums[i]));
  });
  return groups;
}

/** The fewest and most mines the cells of a group hold in any arrangement that fits
 * its sums, of those where that's less than the range given. For each cell and each
 * number it could hold, one arrangement is looked for; each found settles the
 * question for every cell in it. */
function forced(sums: readonly Sum[], least: Int8Array, most: Int8Array, tries: number): { cell: number; from: number; to: number }[] {
  const cells = [...new Set(sums.flatMap((s) => s.cells))];
  const index = new Map(cells.map((c, i) => [c, i]));
  const of: number[][] = cells.map(() => []);
  sums.forEach((s, i) => s.cells.forEach((c) => of[index.get(c)!].push(i)));
  const need = sums.map((s) => s.need);
  // The fewest and the most the cells not filled in could hold.
  const fewest = sums.map((s) => s.cells.reduce((n, c) => n + least[c], 0));
  const fullest = sums.map((s) => s.cells.reduce((n, c) => n + most[c], 0));
  const value = new Int8Array(cells.length).fill(-1);
  /** Bit n: seen holding n. */
  const seen = new Uint16Array(cells.length);
  let budget = 0;

  const put = (i: number, v: number): boolean => {
    value[i] = v;
    let ok = true;
    for (const s of of[i]) {
      need[s] -= v;
      fewest[s] -= least[cells[i]];
      fullest[s] -= most[cells[i]];
      if (need[s] < fewest[s] || need[s] > fullest[s]) ok = false;
    }
    return ok;
  };
  const take = (i: number) => {
    for (const s of of[i]) {
      need[s] += value[i];
      fewest[s] += least[cells[i]];
      fullest[s] += most[cells[i]];
    }
    value[i] = -1;
  };
  /** Whether the cells from `i` on can be filled in. Null: out of tries. */
  const fill = (i: number): boolean | null => {
    while (i < cells.length && value[i] >= 0) i++;
    if (i === cells.length) {
      for (let c = 0; c < cells.length; c++) seen[c] |= 1 << value[c];
      return true;
    }
    if (budget-- <= 0) return null;
    for (let v = least[cells[i]]; v <= most[cells[i]]; v++) {
      const r = put(i, v) ? fill(i + 1) : false;
      take(i);
      if (r !== false) return r;
    }
    return false;
  };
  const possible = (i: number, v: number): boolean => {
    if ((seen[i] & (1 << v)) !== 0) return true;
    budget = tries;
    const r = put(i, v) ? fill(0) : false;
    take(i);
    return r !== false;
  };

  const told: { cell: number; from: number; to: number }[] = [];
  cells.forEach((cell, i) => {
    let [from, to] = [least[cell], most[cell]];
    while (from < to && !possible(i, from)) from++;
    while (to > from && !possible(i, to)) to--;
    if (from > least[cell] || to < most[cell]) told.push({ cell, from, to });
  });
  return told;
}

/** A cell that can be told for certain, for the player to look at next. */
export interface Hint {
  readonly cell: number;
  readonly mine: boolean;
  /** How many mines it holds, if that can be told too. */
  readonly count: number | null;
}

/** What can be told of a board with `open` cells showing `numbers`: a safe cell
 * to open if there is one, or a mined one without its flags, the easiest to tell;
 * null if there's neither. `cap` is the most mines a cell may hold. */
export function findHint(
  topology: Topology,
  numbers: readonly number[],
  mines: number,
  open: readonly boolean[],
  flags: readonly number[],
  cap = 1,
): Hint | null {
  const solver = new Solver(topology, numbers, mines, false, cap, HINTING);
  open.forEach((o, c) => o && solver.open(c));
  solver.run();
  const safe = solver.told.find((c) => solver.state[c] === SAFE);
  if (safe !== undefined) return { cell: safe, mine: false, count: 0 };
  const count = (c: number) => (solver.state[c] === MINE ? solver.least[c] : null);
  const mine = solver.told.find((c) => solver.least[c] > 0 && (flags[c] === 0 || flags[c] !== (count(c) ?? flags[c])));
  return mine === undefined ? null : { cell: mine, mine: true, count: count(mine) };
}

/** In Night Garden, a closed cell that can hold nothing above `level`, or null if
 * none can be told: one that a single number gives away, if there is one. `levels`
 * is what's in each cell, read only for the `open` ones and for their sum. */
export function findFree(topology: Topology, numbers: readonly number[], levels: readonly number[], open: readonly boolean[], level: number, cap: number): Hint | null {
  const total = levels.reduce((a, b) => a + b, 0);
  const solver = new Solver(topology, numbers, total, false, cap);
  open.forEach((o, c) => o && solver.open(c, levels[c]));
  const free = () => open.findIndex((o, c) => !o && solver.most[c] <= level);
  solver.single();
  let cell = free();
  if (cell < 0) {
    solver.run();
    cell = free();
  }
  return cell < 0 ? null : { cell, mine: false, count: null };
}

/** Whether the board can be cleared by logic alone, opening `first` first. */
export function solvable(topology: Topology, numbers: readonly number[], mines: number, first: number, cap = 1): boolean {
  const solver = new Solver(topology, numbers, mines, true, cap);
  solver.open(first);
  return solver.run();
}

/** Move mines (in place, `numbers` too) until the board can be cleared by logic
 * alone from `first`. Where the solver gets stuck, the cells round one of the
 * numbers it's stuck on are emptied of mines or filled with them, swapping with
 * cells out of sight of anything open. That can spoil what was worked out before,
 * so a changed board is solved again from the start. Everything comes from `next`,
 * so the same board is always mended the same way. `effort` is taken from as it
 * works; returns false, the board left part way, if it's not coming right. */
export function mend(topology: Topology, mines: number[], numbers: number[], first: number, next: () => number, effort: { left: number }, cap = 1): boolean {
  const total = mines.reduce((a, b) => a + b, 0);
  const pick = <T>(from: readonly T[]) => from[Math.floor(next() * from.length)];
  for (let round = 0; round < 20; round++) {
    const solver = new Solver(topology, numbers, total, true, cap);
    solver.open(first);
    let changed = false;
    for (let moves = 0; !solver.run(); moves++) {
      if (moves > 40 || effort.left-- <= 0) return false;
      const stuck = solver.stuck();
      const hidden = mines.flatMap((_, c) => (solver.state[c] === UNKNOWN && !topology.neighbors(c).some((n) => solver.state[n] === OPEN) ? [c] : []));
      if (stuck.length === 0) return false;
      const near = solver.unknownRound(pick(stuck));
      const [full, bare] = [near.filter((c) => mines[c] > 0), near.filter((c) => mines[c] === 0)];
      const [spareMines, spareRoom] = [hidden.filter((c) => mines[c] > 0), hidden.filter((c) => mines[c] === 0)];
      const canEmpty = full.length <= spareRoom.length;
      const canFill = bare.length <= spareMines.length;
      if (!canEmpty && !canFill) return false;
      const empty = canEmpty && (!canFill || full.length <= bare.length);
      const [inside, outside] = empty ? [full, spareRoom] : [bare, spareMines];
      for (const cell of inside) {
        const other = pick(outside);
        outside.splice(outside.indexOf(other), 1);
        const [from, to] = empty ? [cell, other] : [other, cell];
        const moved = mines[from];
        mines[from] = 0;
        mines[to] = moved;
        for (const [at, by] of [[from, -moved], [to, moved]]) {
          for (const n of topology.neighbors(at)) {
            numbers[n] += by;
            solver.look(n);
          }
        }
      }
      solver.forget();
      changed = true;
    }
    if (!changed) return true;
  }
  return false;
}
