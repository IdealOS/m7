// A game being played: the board now, the boards before (for undo) and after
// (for redo), and the keyboard's cursor. Everything the player does is an action
// that `reduce` turns into the next session, so clicks, keys and buttons go
// through one place, and the history is part of the data.
//
// Each change also records the step that made it, so a game can be saved as its
// seed and steps, and rebuilt, undo history and all, by replaying them (`resume`).

import { type Board, chord, emptyBoard, flag, type Game, makeDaily, makeGame, mark, middle, mostIn, reveal, status } from "./board.ts";
import { drink } from "./garden.ts";
import type { Mode, Piles, Size } from "./modes.ts";
import { findFree, findHint, type Hint } from "./solver.ts";
import type { Direction } from "./topology.ts";

/** What made a change, to replay it, and the cell it was made on (0 for drinking
 * tea). In Night Garden a cell is marked with a level, or 0 for no mark. */
export type Step = readonly [kind: "reveal" | "flag" | "chord" | "tea", cell: number] | readonly [kind: "mark", cell: number, level: number];

export interface Session {
  readonly game: Game;
  /** A daily puzzle whose day has its result already: this try doesn't count. */
  readonly practice: boolean;
  readonly board: Board;
  readonly past: readonly Board[];
  readonly future: readonly Board[];
  /** The step that made each board after the first: one per `past` board. */
  readonly steps: readonly Step[];
  /** The steps undone, to redo: one per `future` board. */
  readonly undone: readonly Step[];
  /** Whether a cell has been opened in this game (it counts as played), and
   * whether it has been won or lost (even if since undone). */
  readonly played: boolean;
  readonly won: boolean;
  readonly lost: boolean;
  /** Whether the player had help: took back an opening, or was given a hint. */
  readonly assisted: boolean;
  /** The keyboard's cursor, shown once a key is used and hidden by a click. */
  readonly cursor: number | null;
  /** What Hint shows, until the board changes: `none` if nothing can be told. */
  readonly hint: Hint | "none" | null;
}

export type Action =
  /** A click: opens a closed cell, chords on a number. */
  | { readonly type: "press"; readonly cell: number }
  | { readonly type: "flag"; readonly cell: number }
  | { readonly type: "cursor"; readonly dir: Direction }
  /** What a click, or a flag, does where the cursor is. */
  | { readonly type: "pressCursor" }
  | { readonly type: "flagCursor" }
  /** Mark a cell with a level, in Night Garden (0 for no mark); with no cell, the one the cursor's on. */
  | { readonly type: "mark"; readonly cell: number | null; readonly level: number }
  /** Drink a flask of tea, in Night Garden. */
  | { readonly type: "tea" }
  | { readonly type: "undo" }
  | { readonly type: "redo" }
  /** Show a cell that can be told for certain. */
  | { readonly type: "hint" }
  /** Another game: the same mode, size and dealing unless given others. */
  | { readonly type: "new"; readonly seed: number; readonly mode?: Mode; readonly size?: Size; readonly noGuess?: boolean; readonly piles?: Piles | null }
  /** The daily puzzle of `date`. */
  | { readonly type: "daily"; readonly mode: Mode; readonly date: string; readonly practice: boolean };

export function start(mode: Mode, size: Size, seed: number, noGuess: boolean, piles?: Piles | null): Session {
  return begin(makeGame(mode, size, seed, noGuess, piles));
}

export function begin(game: Game, practice = false): Session {
  return {
    game,
    practice,
    board: emptyBoard(game),
    past: [],
    future: [],
    steps: [],
    undone: [],
    played: false,
    won: false,
    lost: false,
    assisted: false,
    cursor: null,
    hint: null,
  };
}

/** `game` rebuilt by making `steps`, then making and undoing `undone`, so undo
 * and redo work as they did. Steps that don't apply (a saved game from another
 * version) end the replay there. */
export function resume(game: Game, steps: readonly Step[], undone: readonly Step[] = []): Session {
  let s = begin(game);
  for (const step of steps) {
    const next = make(s, step);
    if (!next) return s;
    s = next;
  }
  let redoable = 0;
  for (const step of undone) {
    const next = make(s, step);
    if (!next) break;
    s = next;
    redoable++;
  }
  for (let i = 0; i < redoable; i++) s = reduce(s, { type: "undo" });
  return s;
}

/** `s` with `step` made, or null if it does nothing. */
function make(s: Session, step: Step): Session | null {
  const cell = step[1];
  if (cell >= s.game.topology.count) return null;
  const board = changed(s, step);
  if (!board) return null;
  return {
    ...s,
    board,
    past: [...s.past, s.board],
    future: [],
    steps: [...s.steps, step],
    undone: [],
    ...reached(s, board),
  };
}

function changed({ game, board }: Session, step: Step): Board | null {
  switch (step[0]) {
    case "reveal":
      return reveal(game, board, step[1]);
    case "chord":
      return chord(game, board, step[1]);
    case "flag":
      return flag(game, board, step[1]);
    case "mark":
      return mark(board, step[1], step[2]);
    case "tea":
      return drink(board);
  }
}

/** Whether taking back `step` is no help: only opening a cell tells anything. */
const harmless = ([kind]: Step) => kind === "flag" || kind === "mark" || kind === "tea";

/** What's been reached in the game, now that it's come to `board`. */
function reached(s: Session, board: Board): Pick<Session, "played" | "won" | "lost"> {
  const now = status(board);
  return { played: s.played || now !== "ready", won: s.won || now === "won", lost: s.lost || now === "lost" };
}

export function reduce(s: Session, a: Action): Session {
  const next = act(s, a);
  return next.hint !== null && next.board !== s.board ? { ...next, hint: null } : next;
}

function act(s: Session, a: Action): Session {
  switch (a.type) {
    case "new": {
      const next = start(a.mode ?? s.game.mode, a.size ?? s.game.size, a.seed, a.noGuess ?? s.game.noGuess, a.piles ?? s.game.piles);
      return s.cursor === null ? next : { ...next, cursor: middle(next.game.topology) };
    }
    case "daily": {
      const next = begin(makeDaily(a.mode, a.date), a.practice);
      return s.cursor === null ? next : { ...next, cursor: next.game.start };
    }
    case "press":
      return { ...press(s, a.cell), cursor: null };
    case "flag":
      return { ...(make(s, ["flag", a.cell]) ?? s), cursor: null };
    case "cursor":
      // The first key shows the cursor; the next ones move it.
      return { ...s, cursor: s.cursor === null ? middle(s.game.topology) : s.game.topology.step(s.cursor, a.dir) };
    case "pressCursor":
      return s.cursor === null ? { ...s, cursor: middle(s.game.topology) } : press(s, s.cursor);
    case "flagCursor":
      return s.cursor === null ? { ...s, cursor: middle(s.game.topology) } : (make(s, ["flag", s.cursor]) ?? s);
    case "hint": {
      if (status(s.board) !== "playing" || s.game.mode.lies) return s;
      const { field, open, flags, you } = s.board;
      const hint = you ? findFree(s.game.topology, field!.numbers, field!.mines, open, you.level, mostIn(s.game)) : findHint(s.game.topology, field!.numbers, s.game.size.mines, open, flags, mostIn(s.game));
      return hint ? { ...s, hint, assisted: true } : { ...s, hint: "none" };
    }
    case "mark": {
      const cell = a.cell ?? s.cursor;
      if (cell === null) return { ...s, cursor: middle(s.game.topology) };
      return make(s, ["mark", cell, a.level]) ?? s;
    }
    case "tea":
      return make(s, ["tea", 0]) ?? s;
    case "undo": {
      const before = s.past[s.past.length - 1];
      const step = s.steps[s.steps.length - 1];
      if (!before || !step) return s;
      return {
        ...s,
        board: before,
        past: s.past.slice(0, -1),
        future: [s.board, ...s.future],
        steps: s.steps.slice(0, -1),
        undone: [step, ...s.undone],
        assisted: s.assisted || !harmless(step),
      };
    }
    case "redo": {
      const after = s.future[0];
      const step = s.undone[0];
      if (!after || !step) return s;
      return {
        ...s,
        board: after,
        past: [...s.past, s.board],
        future: s.future.slice(1),
        steps: [...s.steps, step],
        undone: s.undone.slice(1),
        ...reached(s, after),
      };
    }
  }
}

const press = (s: Session, cell: number): Session => make(s, [s.board.open[cell] ? "chord" : "reveal", cell]) ?? s;
