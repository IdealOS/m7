// A game being played: the board now, the boards before (for undo) and after
// (for redo), and the keyboard's cursor. Everything the player does is an action
// that `reduce` turns into the next session, so clicks, keys and buttons go
// through one place, and the history is part of the data.
//
// Each change also records the step that made it, so a game can be saved as its
// seed and steps, and rebuilt, undo history and all, by replaying them (`resume`).

import { type Board, chord, emptyBoard, flag, type Game, makeGame, reveal, status } from "./board.ts";
import type { Mode, Size } from "./modes.ts";
import { findHint, type Hint } from "./solver.ts";
import type { Direction } from "./topology.ts";

/** What made a change, to replay it, and the cell it was made on. */
export type Step = readonly [kind: "reveal" | "flag" | "chord", cell: number];

export interface Session {
  readonly game: Game;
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
  | { readonly type: "undo" }
  | { readonly type: "redo" }
  /** Show a cell that can be told for certain. */
  | { readonly type: "hint" }
  /** Another game: the same mode, size and dealing unless given others. */
  | { readonly type: "new"; readonly seed: number; readonly mode?: Mode; readonly size?: Size; readonly noGuess?: boolean };

export function start(mode: Mode, size: Size, seed: number, noGuess: boolean): Session {
  const game = makeGame(mode, size, seed, noGuess);
  return {
    game,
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
  let s = start(game.mode, game.size, game.seed, game.noGuess);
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
  const [kind, cell] = step;
  if (cell >= s.game.topology.count) return null;
  const board = kind === "reveal" ? reveal(s.game, s.board, cell) : kind === "chord" ? chord(s.game, s.board, cell) : flag(s.board, cell);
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
      const next = start(a.mode ?? s.game.mode, a.size ?? s.game.size, a.seed, a.noGuess ?? s.game.noGuess);
      return s.cursor === null ? next : { ...next, cursor: middle(next) };
    }
    case "press":
      return { ...press(s, a.cell), cursor: null };
    case "flag":
      return { ...(make(s, ["flag", a.cell]) ?? s), cursor: null };
    case "cursor":
      // The first key shows the cursor; the next ones move it.
      return { ...s, cursor: s.cursor === null ? middle(s) : s.game.topology.step(s.cursor, a.dir) };
    case "pressCursor":
      return s.cursor === null ? { ...s, cursor: middle(s) } : press(s, s.cursor);
    case "flagCursor":
      return s.cursor === null ? { ...s, cursor: middle(s) } : (make(s, ["flag", s.cursor]) ?? s);
    case "hint": {
      if (status(s.board) !== "playing") return s;
      const { field, open, flags } = s.board;
      const hint = findHint(s.game.topology, field!.numbers, s.game.size.mines, open, flags);
      return hint ? { ...s, hint, assisted: true } : { ...s, hint: "none" };
    }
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
        // Moving a flag gives nothing away; taking back an opening does.
        assisted: s.assisted || step[0] !== "flag",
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

/** Where the cursor starts: the middle of the board. */
function middle(s: Session): number {
  const t = s.game.topology;
  return t.cellAt(t.width / 2, t.height / 2) ?? 0;
}
