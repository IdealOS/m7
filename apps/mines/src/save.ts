// The game in progress as a MinesGame document: its mode, size and seed, the
// steps made and undone, and the time taken. The board and the undo history are
// rebuilt by replaying the steps, so the document stays small. The fields are
// checked when read, so a damaged document starts a new game.

import { makeDaily, makeGame } from "./board.ts";
import { isDay } from "./daily.ts";
import { customSize, type Mode, type Often, type Piles, SHARES, type Size } from "./modes.ts";
import { resume, type Session, type Step } from "./session.ts";

export const MINES_GAME = "MinesGame";

export interface SavedGame {
  readonly mode: string;
  /** The size's id, and for a custom one, what it is. */
  readonly size: string;
  readonly cols: number;
  readonly rows: number;
  readonly mines: number;
  readonly seed: number;
  readonly noGuess: boolean;
  /** Where cells may hold more than one mine, how. */
  readonly most?: number;
  readonly often?: string;
  /** A daily puzzle's day, and whether it was only practice. */
  readonly date?: string;
  readonly practice?: boolean;
  readonly steps: readonly Step[];
  readonly undone: readonly Step[];
  readonly played: boolean;
  readonly won: boolean;
  readonly lost: boolean;
  readonly assisted: boolean;
}

export function saved(s: Session): SavedGame {
  const { mode, size, seed, noGuess, piles } = s.game;
  const { steps, undone, played, won, lost, assisted } = s;
  const day = s.game.date === null ? {} : { date: s.game.date, practice: s.practice };
  return { ...day, ...piles, mode: mode.id, size: size.id, cols: size.cols, rows: size.rows, mines: size.mines, seed, noGuess, steps, undone, played, won, lost, assisted };
}

const whole = (x: unknown): x is number => typeof x === "number" && Number.isInteger(x) && x >= 0;

function isStep(x: unknown): x is Step {
  if (Array.isArray(x) && x[0] === "mark") return x.length === 3 && whole(x[1]) && whole(x[2]);
  return Array.isArray(x) && x.length === 2 && ["reveal", "flag", "chord", "tea"].includes(x[0]) && whole(x[1]);
}

function steps(x: unknown): Step[] | null {
  return Array.isArray(x) && x.every(isStep) ? x : null;
}

function sizeOf(data: Record<string, unknown>, mode: Mode): Size | null {
  if (data.size !== "custom") return mode.sizes.find((s) => s.id === data.size) ?? null;
  const { cols, rows, mines } = data;
  if (mode.fixed || !whole(cols) || !whole(rows) || !whole(mines)) return null;
  const size = customSize(cols, rows, mines);
  return size.cols === cols && size.rows === rows && size.mines === mines ? size : null;
}

function pilesOf({ most, often }: Record<string, unknown>): Piles | null {
  if ((most !== 2 && most !== 3) || typeof often !== "string" || !Object.hasOwn(SHARES, often)) return null;
  return { most, often: often as Often };
}

/** The session a MinesGame document's `data` saved, or null if it isn't one in
 * one of `modes`. */
export function restore(data: Record<string, unknown>, modes: readonly Mode[]): Session | null {
  const mode = modes.find((m) => m.id === data.mode);
  const size = mode && sizeOf(data, mode);
  const done = steps(data.steps);
  const undone = steps(data.undone ?? []);
  if (!mode || !size || !whole(data.seed) || !done || !undone) return null;
  if (mode.daily && !isDay(data.date)) return null;
  const piles = mode.piles ? pilesOf(data) : null;
  if (mode.piles && !piles) return null;
  const game = mode.daily ? makeDaily(mode, data.date as string) : makeGame(mode, size, data.seed, data.noGuess === true, piles);
  const s = { ...resume(game, done, undone), practice: data.practice === true };
  // What was reached stays so, even if it was undone; and what replaying the
  // undone steps reached was reached before.
  return { ...s, played: s.played || data.played === true, won: s.won || data.won === true, lost: s.lost || data.lost === true, assisted: data.assisted === true };
}

/** The time a MinesGame document's game had taken, in ms. */
export function timeOf(data: Record<string, unknown>): number {
  return typeof data.time === "number" && data.time >= 0 ? data.time : 0;
}
