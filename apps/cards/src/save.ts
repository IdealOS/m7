// The game in progress as a CardGame document: which game, its variant and
// seed, and the steps made and undone. Everything else (the cards, the undo
// history) is rebuilt by replaying the steps, so the document stays small.
// The fields are checked when read, so a damaged document starts a new game.

import type { Rules } from "./game.ts";
import { resume, type Session, type Step } from "./session.ts";

export const CARD_GAME = "CardGame";

export interface SavedGame {
  readonly game: string;
  readonly variant: string;
  readonly seed: number;
  readonly steps: readonly Step[];
  readonly undone: readonly Step[];
  readonly played: boolean;
  readonly won: boolean;
}

export function saved(s: Session): SavedGame {
  return { game: s.rules.id, variant: s.variant, seed: s.seed, steps: s.steps, undone: s.undone, played: s.played, won: s.won };
}

function isStep(x: unknown): x is Step {
  return x === "stock" || x === "restart" || (Array.isArray(x) && x.length === 3 && x.every((n) => Number.isInteger(n) && n >= 0));
}

function steps(x: unknown): Step[] | null {
  return Array.isArray(x) && x.every(isStep) ? x : null;
}

/** The session a CardGame document's `data` saved, or null if it doesn't hold
 * one of `games`. */
export function restore(data: Record<string, unknown>, games: readonly Rules[]): Session | null {
  const rules = games.find((g) => g.id === data.game);
  const { seed, variant } = data;
  const done = steps(data.steps);
  const undone = steps(data.undone ?? []);
  if (!rules || typeof seed !== "number" || !Number.isInteger(seed) || typeof variant !== "string" || !done || !undone) return null;
  const known = rules.variants.length === 0 ? variant === "" : rules.variants.some((v) => v.name === variant);
  if (!known) return null;
  const s = resume(rules, seed, variant, done, undone);
  // A game counted before stays counted, even if the moves were all undone.
  return { ...s, played: s.played || data.played === true, won: s.won || data.won === true };
}
