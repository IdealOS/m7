// Showing a change one card at a time. A move can set off a run of safe moves
// to the foundations (in FreeCell, the whole end of a won game); the session
// makes them all at once, and keeps the states it passed through (`between`),
// so the table can show them in turn, each card sliding up after the last.

import type { State } from "./game.ts";
import { movedBetween, type Session } from "./session.ts";

/** One picture of the table while a change plays out. */
export interface Frame {
  readonly state: State;
  /** Cards drawn above the rest: those moved since the change began. */
  readonly moved: readonly string[];
}

/** What to show, in turn, for the change from `before` to `s`: each state it
 * passed through, then where it ended. */
export function frames(before: State, s: Session): Frame[] {
  if (s.between.length === 0) return [{ state: s.state, moved: s.moved }];
  return [...s.between, s.state].map((state) => ({ state, moved: movedBetween(before, state) }));
}
