// A board and what can be done to it: open a cell, flag one, or chord (open the
// rest round a number whose mines are all flagged). A game is its mode, size and
// seed; the mines go down at the first opening, clear of it, so the first is
// always safe. Boards are never changed in place: each move gives a new one, or
// null when it does nothing.

import { daySeed } from "./daily.ts";
import { layGarden, START, TOP, walk, type You } from "./garden.ts";
import { tellLies } from "./liars.ts";
import { type Mode, type Piles, SHARES, type Size } from "./modes.ts";
import { random, shuffled } from "./random.ts";
import { mend } from "./solver.ts";
import type { Topology } from "./topology.ts";

export interface Game {
  readonly mode: Mode;
  readonly size: Size;
  readonly seed: number;
  /** Deal only boards that can be cleared by logic, without a guess. */
  readonly noGuess: boolean;
  /** The day a daily puzzle is for; null for any other game. */
  readonly date: string | null;
  /** The cell that must be opened first, or null for any: a daily puzzle's board
   * is laid round it, to be the same for everyone. */
  readonly start: number | null;
  /** How mines pile up; null where a cell holds one at most. */
  readonly piles: Piles | null;
  readonly topology: Topology;
}

/** The most mines a cell may hold. */
export const mostIn = (game: Game): number => (game.size.night ? TOP : (game.piles?.most ?? 1));

export function makeGame(mode: Mode, size: Size, seed: number, noGuess: boolean, piles?: Piles | null): Game {
  const topology = mode.topology(size.cols, size.rows);
  return { mode, size, seed, noGuess, date: null, start: null, piles: mode.piles ? (piles ?? mode.piles) : null, topology };
}

/** The daily puzzle of `date`, in a mode that has one. */
export function makeDaily(mode: Mode, date: string): Game {
  const game = makeGame(mode, mode.sizes[0], daySeed(date), true);
  return { ...game, date, start: middle(game.topology) };
}

/** The cell in the middle of a board. */
export const middle = (t: Topology): number => t.cellAt(t.width / 2, t.height / 2) ?? 0;

/** Where the mines are, and the number each safe cell shows. */
export interface Field {
  /** How many mines are in each cell, or in Night Garden, the level of its creature. */
  readonly mines: readonly number[];
  readonly numbers: readonly number[];
  /** The cells with a flask of tea, in Night Garden. */
  readonly tea: readonly number[];
  /** The cells whose numbers are off by one, in liar mode. */
  readonly liars: readonly number[];
  /** Whether it's known that it can be cleared without a guess. */
  readonly sure: boolean;
}

export interface Board {
  /** Null until the first cell is opened. */
  readonly field: Field | null;
  readonly open: readonly boolean[];
  /** How many flags are on each cell. */
  readonly flags: readonly number[];
  /** The numbers suspected of lying, in liar mode. */
  readonly doubts: readonly number[];
  /** The mine that was opened, which lost the game. */
  readonly exploded: number | null;
  /** How many safe cells are still to open (before the first is, with a mine to a cell). */
  readonly left: number;
  /** How the player stands in Night Garden, where `left` is the creatures still out
   * and `exploded` the cell of the one that took the last heart. */
  readonly you: You | null;
}

export type Status = "ready" | "playing" | "won" | "lost";

export function emptyBoard(game: Game): Board {
  const { count } = game.topology;
  return {
    field: null,
    open: Array<boolean>(count).fill(false),
    flags: Array<number>(count).fill(0),
    doubts: [],
    exploded: null,
    left: count - game.size.mines,
    you: game.size.night ? START : null,
  };
}

export function status(b: Board): Status {
  if (b.exploded !== null) return "lost";
  if (b.left === 0) return "won";
  return b.field ? "playing" : "ready";
}

/** How many times a board may be moved on from where the solver is stuck before
 * a deal that needs no guess is given up on. Only a custom board packed with
 * mines comes near it. */
const EFFORT = 120;

/** The mines of `game` when `first` is opened first. The seed puts the cells in
 * an order and the mines go in the earliest, passing over `first` and the cells
 * round it (or `first` alone, on a board too full for that), so a seed's board is
 * the same wherever it's started but for the mines near the start.
 *
 * With no guessing, a board that can't be cleared by logic from there is mended
 * (solver.ts), or if that fails dealt again, all from the same seed. So the
 * same seed and first cell always give the same board, but another first cell may
 * give quite another. A saved game counts on that: a change to the solver or to
 * this can change the board of a game saved before it. */
export function layField(game: Game, first: number): Field {
  const { topology, mode, size } = game;
  const next = random(game.seed);
  let clear = new Set([first, ...topology.neighbors(first)]);
  if (topology.count - clear.size < size.mines) clear = new Set([first]);
  if (size.night) {
    const { mines, tea } = layGarden(topology, size.night, clear, next);
    // A creature that has left shows its cell's number too.
    return { mines, numbers: mines.map((_, cell) => mode.number(topology, mines, cell)), tea, liars: [], sure: false };
  }
  const deal = (): number[] => {
    const order = shuffled(Array.from({ length: topology.count }, (_, i) => i), next);
    const mines = Array<number>(topology.count).fill(0);
    const free = order.filter((c) => !clear.has(c));
    let left = size.mines;
    for (let i = 0; left > 0; i++) {
      mines[free[i]] = game.piles ? pile(game.piles, left, next) : 1;
      left -= mines[free[i]];
    }
    return mines;
  };
  const count = (mines: readonly number[]) => mines.map((_, cell) => mode.number(topology, mines, cell));
  const dealt = deal();
  let [mines, numbers, sure] = [dealt, count(dealt), false];
  // With numbers that lie, logic from true ones says nothing about guesses.
  if (game.noGuess && !mode.lies) {
    const effort = { left: EFFORT };
    for (mines = [...dealt]; ; mines = deal(), numbers = count(mines)) {
      sure = mend(topology, mines, numbers, first, next, effort, mostIn(game));
      if (sure || effort.left <= 0) break;
    }
    if (!sure) [mines, numbers] = [dealt, count(dealt)];
  }
  numbers = numbers.map((n, cell) => (mines[cell] > 0 ? 0 : n));
  return { mines, numbers, tea: [], liars: mode.lies ? tellLies(topology, mines, numbers, next) : [], sure };
}

/** How many mines the next mined cell gets, with `left` to go down. */
function pile(piles: Piles, left: number, next: () => number): number {
  if (next() >= SHARES[piles.often]) return 1;
  return Math.min(left, piles.most === 3 && next() < 0.5 ? 3 : 2);
}

/** `b` with `cells` opened, and the cells round every 0 among them, and so on. */
function openCells(game: Game, b: Board, field: Field, cells: readonly number[]): Board {
  if (game.size.night) return walk(game, game.size.night, b, field, cells);
  const open = [...b.open];
  let { left, exploded } = b;
  const todo = [...cells];
  while (todo.length > 0) {
    const cell = todo.pop()!;
    if (open[cell] || b.flags[cell] > 0) continue;
    if (field.mines[cell] > 0) {
      exploded ??= cell;
      continue;
    }
    open[cell] = true;
    left--;
    if (field.numbers[cell] === 0) todo.push(...game.topology.neighbors(cell));
  }
  return { ...b, field, open, left, exploded };
}

const over = (b: Board) => b.exploded !== null || b.left === 0;

export function reveal(game: Game, b: Board, cell: number): Board | null {
  // A creature marked as one you can handle may be sent home.
  if (over(b) || b.open[cell] || b.flags[cell] > (b.you?.level ?? 0)) return null;
  if (!b.field && game.start !== null && cell !== game.start) return null;
  if (b.field) return openCells(game, b, b.field, [cell]);
  const field = layField(game, cell);
  return openCells(game, { ...b, left: field.mines.filter((m) => m > 0 === (b.you !== null)).length }, field, [cell]);
}

/** Put a flag on a closed cell, up to as many as it may hold mines, then take them
 * off. In liar mode, on a number: suspect it, or stop. */
export function flag(game: Game, b: Board, cell: number): Board | null {
  if (game.mode.lies && !over(b) && b.open[cell] && b.field!.numbers[cell] > 0) {
    return { ...b, doubts: b.doubts.includes(cell) ? b.doubts.filter((c) => c !== cell) : [...b.doubts, cell] };
  }
  if (over(b) || b.open[cell]) return null;
  return { ...b, flags: b.flags.map((f, c) => (c === cell ? (f + 1) % (mostIn(game) + 1) : f)) };
}

/** In Night Garden, mark a closed cell with the level it's thought to hold; 0 takes the mark off. */
export function mark(b: Board, cell: number, level: number): Board | null {
  if (!b.you || over(b) || b.open[cell] || level > TOP || b.flags[cell] === level) return null;
  return { ...b, flags: b.flags.map((f, c) => (c === cell ? level : f)) };
}

/** The closed, unflagged cells round `cell`. */
export function closedRound(game: Game, b: Board, cell: number): number[] {
  return game.topology.neighbors(cell).filter((c) => !b.open[c] && b.flags[c] === 0);
}

export function chord(game: Game, b: Board, cell: number): Board | null {
  if (over(b) || !b.field || !b.open[cell]) return null;
  const n = b.field.numbers[cell];
  // In Night Garden, the creatures that have left are still in the number.
  const { mines } = b.field;
  const flagged = game.topology.neighbors(cell).reduce((sum, c) => sum + (b.open[c] ? mines[c] : b.flags[c]), 0);
  const rest = closedRound(game, b, cell);
  if (n === 0 || flagged !== n || rest.length === 0) return null;
  return openCells(game, b, b.field, rest);
}

/** The mines not flagged yet: below 0 with too many flags, and none after a win.
 * In Night Garden, the creatures still out. */
export function minesLeft(game: Game, b: Board): number {
  if (b.left === 0) return 0;
  if (b.you) return b.field ? b.left : game.size.mines;
  return game.size.mines - b.flags.reduce((sum, f) => sum + f, 0);
}

/** What a cell shows: `doubt` is a number suspected of lying, and `liar` one that
 * did, told when the game is over, opened or not. `met` is a creature that has left, and `tea` a flask found.
 * When the game is over, the mines show: flagged ones as they are, and a flag with
 * no mine under it crossed out. (A cell flagged with the wrong number of mines
 * shows its mines.) */
export type Look = "closed" | "flag" | "wrong" | "mine" | "exploded" | "empty" | "number" | "met" | "tea" | "doubt" | "liar";

export function look(b: Board, cell: number): Look {
  if (over(b) && b.field?.liars.includes(cell)) return "liar";
  if (b.open[cell] && b.doubts.includes(cell)) return "doubt";
  if (b.open[cell] && b.field!.mines[cell] > 0) return "met";
  if (b.open[cell] && b.field!.tea.includes(cell)) return "tea";
  if (b.open[cell]) return b.field!.numbers[cell] === 0 ? "empty" : "number";
  if (b.exploded === cell) return "exploded";
  const mined = b.field !== null && b.field.mines[cell] > 0;
  if (b.exploded !== null && b.flags[cell] > 0 && b.flags[cell] !== b.field!.mines[cell]) return mined ? "mine" : "wrong";
  if (b.flags[cell] > 0) return "flag";
  if (!mined) return "closed";
  // A win flags the mines left.
  return b.exploded !== null ? "mine" : b.left === 0 ? "flag" : "closed";
}

/** How many flags or mines a cell shows, or its number. */
export function amount(b: Board, cell: number): number {
  const l = look(b, cell);
  if (l === "number" || l === "met" || l === "tea" || l === "doubt" || l === "liar") return b.field!.numbers[cell];
  if (l === "flag" && b.left > 0) return b.flags[cell];
  return l === "flag" || l === "mine" || l === "exploded" ? b.field!.mines[cell] : 0;
}
