// Statistics for each game and variant: games played and won, the fewest moves
// a win took, and the run of wins. They change when a game gets its first move
// (played), when it's won, and when a game that was played but not won is left
// for another (the run of wins ends).

import type { Session } from "./session.ts";

export const CARD_STATS = "CardStats";

export interface Stats {
  readonly game: string;
  readonly variant: string;
  readonly played: number;
  readonly won: number;
  /** The fewest moves a win took; 0 before the first win. */
  readonly best: number;
  readonly streak: number;
  readonly bestStreak: number;
}

export function empty(game: string, variant: string): Stats {
  return { game, variant, played: 0, won: 0, best: 0, streak: 0, bestStreak: 0 };
}

/** The game and variant a session's statistics go under. */
export function keyOf(s: Session): { game: string; variant: string } {
  return { game: s.rules.id, variant: s.variant };
}

/** What happened between session `a` and session `b`, for the statistics, in order. */
export type Outcome =
  | { readonly kind: "played"; readonly game: string; readonly variant: string }
  | { readonly kind: "won"; readonly game: string; readonly variant: string; readonly moves: number }
  | { readonly kind: "lost"; readonly game: string; readonly variant: string };

export function outcomes(a: Session, b: Session): Outcome[] {
  const out: Outcome[] = [];
  const sameGame = a.rules === b.rules && a.variant === b.variant && a.seed === b.seed;
  if (!sameGame) {
    // A new game: the one left ends a run of wins if it was played and not won.
    if (a.played && !a.won) out.push({ kind: "lost", ...keyOf(a) });
    if (b.played) out.push({ kind: "played", ...keyOf(b) });
    if (b.won) out.push({ kind: "won", ...keyOf(b), moves: b.state.moves });
    return out;
  }
  if (!a.played && b.played) out.push({ kind: "played", ...keyOf(b) });
  if (!a.won && b.won) out.push({ kind: "won", ...keyOf(b), moves: b.state.moves });
  return out;
}

/** `stats` after `o`, which must be for its game and variant. */
export function record(stats: Stats, o: Outcome): Stats {
  switch (o.kind) {
    case "played":
      return { ...stats, played: stats.played + 1 };
    case "won": {
      const streak = stats.streak + 1;
      return {
        ...stats,
        won: stats.won + 1,
        best: stats.best === 0 ? o.moves : Math.min(stats.best, o.moves),
        streak,
        bestStreak: Math.max(stats.bestStreak, streak),
      };
    }
    case "lost":
      return { ...stats, streak: 0 };
  }
}

/** A CardStats document's `data` as Stats, or null if it isn't one. */
export function statsOf(data: Record<string, unknown>): Stats | null {
  const count = (x: unknown) => (typeof x === "number" && Number.isInteger(x) && x >= 0 ? x : null);
  const { game, variant } = data;
  const [played, won, best, streak, bestStreak] = [data.played, data.won, data.best, data.streak, data.bestStreak].map(count);
  if (typeof game !== "string" || typeof variant !== "string") return null;
  if (played === null || won === null || best === null || streak === null || bestStreak === null) return null;
  return { game, variant, played, won, best, streak, bestStreak };
}

/** A share of games won, as a whole percentage: "0%" with none played. */
export function winRate(s: Stats): string {
  return `${s.played === 0 ? 0 : Math.round((100 * s.won) / s.played)}%`;
}
