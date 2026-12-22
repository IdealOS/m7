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
// round a cell with at most one in each, so any shape of board works.

import type { Topology } from "./topology.ts";

const UNKNOWN = 0;
const OPEN = 1;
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
  /** The cells worked out, in order: the easiest first. */
  readonly told: number[] = [];
  private readonly topology: Topology;
  private readonly numbers: ArrayLike<number>;
  private readonly work: Work;
  /** Whether cells worked out to be safe are opened, showing their numbers. */
  private readonly opens: boolean;
  /** Of each cell's neighbors, how many are unknown, and how many are known mines. */
  private readonly unknown: Int16Array;
  private readonly found: Int16Array;
  /** Cells and mines not yet worked out. */
  left: number;
  minesLeft: number;
  /** Numbers to look at again by rule 1, and by rule 2. */
  private readonly first: number[] = [];
  private readonly second: number[] = [];
  private readonly waiting: Uint8Array;
  private readonly seen: Int32Array;
  private stamp = 0;

  /** `numbers` are read only for cells that are open. */
  constructor(topology: Topology, numbers: ArrayLike<number>, mines: number, opens: boolean, work: Work = DEALING) {
    const n = topology.count;
    this.topology = topology;
    this.numbers = numbers;
    this.work = work;
    this.opens = opens;
    this.state = new Uint8Array(n);
    this.unknown = new Int16Array(n);
    this.found = new Int16Array(n);
    this.waiting = new Uint8Array(n);
    this.seen = new Int32Array(n);
    this.left = n;
    this.minesLeft = mines;
    for (let c = 0; c < n; c++) this.unknown[c] = topology.neighbors(c).length;
  }

  /** `cell` is safe and its number shows. */
  open(cell: number): void {
    if (this.state[cell] === OPEN) return;
    if (this.state[cell] === UNKNOWN) this.known(cell, OPEN);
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

  private known(cell: number, as: number): void {
    this.state[cell] = as;
    this.left--;
    if (as === MINE) this.minesLeft--;
    for (const n of this.topology.neighbors(cell)) {
      this.unknown[n]--;
      if (as === MINE) this.found[n]++;
      this.look(n);
    }
  }

  private safe(cell: number): void {
    if (this.state[cell] !== UNKNOWN) return;
    this.told.push(cell);
    if (this.opens) this.open(cell);
    else this.known(cell, SAFE);
  }

  private mine(cell: number): void {
    if (this.state[cell] !== UNKNOWN) return;
    this.told.push(cell);
    this.known(cell, MINE);
  }

  /** The mines still to find round an open cell. */
  need(cell: number): number {
    return this.numbers[cell] - this.found[cell];
  }

  /** The numbers with something still to find round them. */
  unfinished(): number[] {
    const out: number[] = [];
    for (let c = 0; c < this.state.length; c++) if (this.state[c] === OPEN && this.unknown[c] > 0) out.push(c);
    return out;
  }

  unknownRound(cell: number): number[] {
    return this.topology.neighbors(cell).filter((c) => this.state[c] === UNKNOWN);
  }

  /** Work out all that can be. Returns whether that's every cell. */
  run(): boolean {
    while (this.left > 0) {
      if (this.single() || this.count() || this.pairs() || this.whatIf()) continue;
      return false;
    }
    return true;
  }

  private single(): boolean {
    let did = false;
    while (this.first.length > 0) {
      const c = this.first.pop()!;
      this.waiting[c] &= ~1;
      const unknown = this.unknown[c];
      if (unknown === 0) continue;
      const need = this.need(c);
      if (need !== 0 && need !== unknown) continue;
      for (const n of this.topology.neighbors(c)) {
        if (this.state[n] !== UNKNOWN) continue;
        if (need === 0) this.safe(n);
        else this.mine(n);
      }
      did = true;
    }
    return did;
  }

  private count(): boolean {
    if (this.left === 0 || (this.minesLeft !== 0 && this.minesLeft !== this.left)) return false;
    const mines = this.minesLeft > 0;
    for (let c = 0; c < this.state.length; c++) {
      if (this.state[c] !== UNKNOWN) continue;
      if (mines) this.mine(c);
      else this.safe(c);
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
    const more = this.need(a) - this.need(b);
    if (more === onlyA.length) {
      onlyA.forEach((c) => this.mine(c));
      onlyB.forEach((c) => this.safe(c));
      return true;
    }
    if (-more === onlyB.length) {
      onlyB.forEach((c) => this.mine(c));
      onlyA.forEach((c) => this.safe(c));
      return true;
    }
    return false;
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
      const { safe, mines } = forced(group, this.work.tries);
      safe.forEach((c) => this.safe(c));
      mines.forEach((c) => this.mine(c));
      did ||= safe.length + mines.length > 0;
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

/** The cells of a group that are safe, or mines, in every arrangement that fits
 * its sums. For each cell and each way it could be, one arrangement is looked
 * for; each found settles the question for every cell in it. */
function forced(sums: readonly Sum[], tries: number): { safe: number[]; mines: number[] } {
  const cells = [...new Set(sums.flatMap((s) => s.cells))];
  const index = new Map(cells.map((c, i) => [c, i]));
  const of: number[][] = cells.map(() => []);
  sums.forEach((s, i) => s.cells.forEach((c) => of[index.get(c)!].push(i)));
  const need = sums.map((s) => s.need);
  const free = sums.map((s) => s.cells.length);
  const value = new Int8Array(cells.length).fill(-1);
  /** Bit 1: seen safe; bit 2: seen as a mine. */
  const seen = new Uint8Array(cells.length);
  let budget = 0;

  const put = (i: number, v: number): boolean => {
    value[i] = v;
    let ok = true;
    for (const s of of[i]) {
      need[s] -= v;
      free[s]--;
      if (need[s] < 0 || need[s] > free[s]) ok = false;
    }
    return ok;
  };
  const take = (i: number) => {
    for (const s of of[i]) {
      need[s] += value[i];
      free[s]++;
    }
    value[i] = -1;
  };
  /** Whether the cells from `i` on can be filled in. Null: out of tries. */
  const fill = (i: number): boolean | null => {
    while (i < cells.length && value[i] >= 0) i++;
    if (i === cells.length) {
      for (let c = 0; c < cells.length; c++) seen[c] |= value[c] === 1 ? 2 : 1;
      return true;
    }
    if (budget-- <= 0) return null;
    for (const v of [0, 1]) {
      const r = put(i, v) ? fill(i + 1) : false;
      take(i);
      if (r !== false) return r;
    }
    return false;
  };

  const safe: number[] = [];
  const mines: number[] = [];
  for (let i = 0; i < cells.length; i++) {
    for (const v of [0, 1]) {
      if ((seen[i] & (v + 1)) !== 0) continue;
      budget = tries;
      const r = put(i, v) ? fill(0) : false;
      take(i);
      if (r !== false) continue;
      (v === 1 ? safe : mines).push(cells[i]);
      break;
    }
  }
  return { safe, mines };
}

/** A cell that can be told for certain, for the player to look at next. */
export interface Hint {
  readonly cell: number;
  readonly mine: boolean;
}

/** What can be told of a board with `open` cells showing `numbers`: a safe cell
 * to open if there is one, or a mine with no flag, the easiest to tell; null if
 * there's neither. */
export function findHint(
  topology: Topology,
  numbers: readonly number[],
  mines: number,
  open: readonly boolean[],
  flags: readonly number[],
): Hint | null {
  const solver = new Solver(topology, numbers, mines, false, HINTING);
  open.forEach((o, c) => o && solver.open(c));
  solver.run();
  const safe = solver.told.find((c) => solver.state[c] === SAFE);
  if (safe !== undefined) return { cell: safe, mine: false };
  const mine = solver.told.find((c) => solver.state[c] === MINE && flags[c] === 0);
  return mine === undefined ? null : { cell: mine, mine: true };
}

/** Whether the board can be cleared by logic alone, opening `first` first. */
export function solvable(topology: Topology, numbers: readonly number[], mines: number, first: number): boolean {
  const solver = new Solver(topology, numbers, mines, true);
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
export function mend(topology: Topology, mines: number[], numbers: number[], first: number, next: () => number, effort: { left: number }): boolean {
  const total = mines.reduce((a, b) => a + b, 0);
  const pick = <T>(from: readonly T[]) => from[Math.floor(next() * from.length)];
  for (let round = 0; round < 20; round++) {
    const solver = new Solver(topology, numbers, total, true);
    solver.open(first);
    let changed = false;
    for (let moves = 0; !solver.run(); moves++) {
      if (moves > 40 || effort.left-- <= 0) return false;
      const stuck = solver.unfinished();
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
        mines[from] = 0;
        mines[to] = 1;
        for (const [at, by] of [[from, -1], [to, 1]]) {
          for (const n of topology.neighbors(at)) {
            numbers[n] += by;
            solver.look(n);
          }
        }
      }
      changed = true;
    }
    if (!changed) return true;
  }
  return false;
}
