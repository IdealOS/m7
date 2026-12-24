// A game being played: its layout, the board now, the selected tile, and the
// boards before (for undo) and after (for redo). Everything the player does is
// an action that `reduce` turns into the next session, so clicks, drags, keys
// and buttons go through one place, and the history is part of the data.
//
// Each change also records the step that made it, so a game can be saved as its
// seed and steps, and rebuilt, undo history and all, by replaying them (`resume`).

import { type Board, canMatch, deal, hint, isFree, type Pair, shuffle, take, won } from "./board.ts";
import { type Direction, nearest } from "./cursor.ts";
import type { Layout } from "./layouts.ts";

/** What made a change, to replay it: a pair taken, a shuffle, or a restart. */
export type Step = readonly [number, number] | "shuffle" | "restart";

export interface Session {
  readonly layout: Layout;
  readonly seed: number;
  readonly board: Board;
  readonly past: readonly Board[];
  readonly future: readonly Board[];
  /** The step that made each board after the first: one per `past` board. */
  readonly steps: readonly Step[];
  /** The steps undone, to redo: one per `future` board. */
  readonly undone: readonly Step[];
  /** Whether a pair has been taken in this game (it counts as played), and
   * whether it has been won (even if since undone). */
  readonly played: boolean;
  readonly won: boolean;
  /** The spot of the tile picked to match, if any. */
  readonly selected: number | null;
  /** The keyboard's cursor, on a free tile, shown once a key is used and hidden by a click. */
  readonly cursor: number | null;
  /** The pair Hint shows, until the next change. */
  readonly hint: Pair | null;
  /** Shuffle was asked for but no arrangement of the tiles left can be cleared. */
  readonly noShuffle: boolean;
}

export type Action =
  | { readonly type: "tile"; readonly spot: number }
  /** The tile at `spot` dragged onto the tile at `to` (null: let go elsewhere). */
  | { readonly type: "drag"; readonly spot: number; readonly to: number | null }
  | { readonly type: "cursor"; readonly dir: Direction }
  /** Space or Enter: what clicking the cursor's tile does. */
  | { readonly type: "press" }
  | { readonly type: "deselect" }
  | { readonly type: "hint" }
  | { readonly type: "shuffle" }
  | { readonly type: "undo" }
  | { readonly type: "redo" }
  | { readonly type: "restart" }
  | { readonly type: "new"; readonly seed: number; readonly layout?: Layout };

/** A new session: game `seed` on `layout`. */
export function start(layout: Layout, seed: number): Session {
  return {
    layout,
    seed,
    board: deal(layout, seed),
    past: [],
    future: [],
    steps: [],
    undone: [],
    played: false,
    won: false,
    selected: null,
    cursor: null,
    hint: null,
    noShuffle: false,
  };
}

/** Game `seed` on `layout`, rebuilt by making `steps`, then making and undoing
 * `undone`, so undo and redo work as they did. Steps that don't apply (a saved
 * game from another version) end the replay there. */
export function resume(layout: Layout, seed: number, steps: readonly Step[], undone: readonly Step[] = []): Session {
  let s = start(layout, seed);
  for (const step of steps) {
    const next = replay(s, step);
    if (!next) return s;
    s = next;
  }
  let redoable = 0;
  for (const step of undone) {
    const next = replay(s, step);
    if (!next) break;
    s = next;
    redoable++;
  }
  for (let i = 0; i < redoable; i++) s = reduce(s, { type: "undo" });
  return s;
}

/** `s` with `step` made, or null if it can't be. */
function replay(s: Session, step: Step): Session | null {
  if (step === "restart") return reduce(s, { type: "restart" });
  if (step === "shuffle") {
    const next = reduce(s, { type: "shuffle" });
    return next.board === s.board ? null : next;
  }
  const [a, b] = step;
  return canMatch(s.layout, s.board, a, b) ? pair(s, a, b) : null;
}

export function reduce(s: Session, a: Action): Session {
  const next = act(s, a);
  const hintKept = a.type === "hint" || a.type === "cursor" || (next.board === s.board && a.type !== "restart");
  const tidy = { ...next, hint: hintKept ? next.hint : null, noShuffle: a.type === "shuffle" ? next.noShuffle : false };
  // A click or a drag hides the cursor; anything else keeps it on a free tile.
  if (a.type === "tile" || a.type === "drag") return tidy.cursor === null ? tidy : { ...tidy, cursor: null };
  return tidy.cursor === null ? tidy : { ...tidy, cursor: onFree(tidy, tidy.cursor) };
}

function act(s: Session, a: Action): Session {
  switch (a.type) {
    case "new": {
      const next = start(a.layout ?? s.layout, a.seed);
      return s.cursor === null ? next : { ...next, cursor: onFree(next, null) };
    }
    case "tile":
      return click(s, a.spot);
    case "drag":
      return a.to !== null && canMatch(s.layout, s.board, a.spot, a.to) ? pair(s, a.spot, a.to) : { ...s, selected: null };
    case "cursor": {
      // The first key shows the cursor; the next ones move it.
      if (s.cursor === null) return { ...s, cursor: onFree(s, s.selected) };
      return { ...s, cursor: nearest(s.layout, s.board, s.cursor, a.dir) ?? s.cursor };
    }
    case "press":
      return s.cursor === null ? { ...s, cursor: onFree(s, s.selected) } : click(s, s.cursor);
    case "deselect":
      return { ...s, selected: null };
    case "hint":
      return { ...s, hint: hint(s.layout, s.board) };
    case "shuffle": {
      const shuffled = shuffle(s.layout, s.board, shuffleSeed(s));
      return shuffled ? change(s, shuffled, "shuffle") : { ...s, selected: null, noShuffle: true };
    }
    case "restart":
      return s.steps.length === 0 ? s : change(s, deal(s.layout, s.seed), "restart");
    case "undo": {
      const before = s.past[s.past.length - 1];
      const step = s.steps[s.steps.length - 1];
      if (!before || step === undefined) return { ...s, selected: null };
      return {
        ...s,
        board: before,
        past: s.past.slice(0, -1),
        future: [s.board, ...s.future],
        steps: s.steps.slice(0, -1),
        undone: [step, ...s.undone],
        selected: null,
      };
    }
    case "redo": {
      const after = s.future[0];
      const step = s.undone[0];
      if (!after || step === undefined) return { ...s, selected: null };
      return {
        ...s,
        board: after,
        past: [...s.past, s.board],
        future: s.future.slice(1),
        steps: [...s.steps, step],
        undone: s.undone.slice(1),
        won: s.won || won(after),
        selected: null,
      };
    }
  }
}

/** A different shuffle each time, the same when the game is replayed. */
function shuffleSeed(s: Session): number {
  return (Math.imul(s.seed, 7919) + 104_729 * (s.steps.length + 1)) >>> 0;
}

/** A click on the tile at `spot`: pick it, put it down, or take it with the
 * picked one if they match. A tile that isn't free can't be picked. */
function click(s: Session, spot: number): Session {
  if (s.selected === spot) return { ...s, selected: null };
  if (s.selected !== null && canMatch(s.layout, s.board, s.selected, spot)) return pair(s, s.selected, spot);
  return { ...s, selected: isFree(s.layout, s.board, spot) ? spot : null };
}

/** Take the pair at `a` and `b` (it's been checked). */
function pair(s: Session, a: number, b: number): Session {
  return change(s, take(s.layout, s.board, a, b), [a, b]);
}

/** `s` moved on to `board` by `step`, with the old board kept for undo. */
function change(s: Session, board: Board, step: Step): Session {
  return {
    ...s,
    board,
    past: [...s.past, s.board],
    future: [],
    steps: [...s.steps, step],
    undone: [],
    played: s.played || board.moves > 0,
    won: s.won || won(board),
    selected: null,
  };
}

/** The cursor kept on a free tile: `at` if it's on one, else the nearest. */
function onFree(s: Session, at: number | null): number | null {
  if (at !== null && isFree(s.layout, s.board, at)) return at;
  return nearest(s.layout, s.board, at, null);
}
