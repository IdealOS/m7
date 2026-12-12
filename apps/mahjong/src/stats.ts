// Statistics for each layout: games played and won, the run of wins, and the
// wins made without a shuffle. They change when a game gets its first pair taken
// (played), when it's won, and when a game that was played but not won is
// left for another (the run of wins ends).

import type { Session } from "./session.ts";

export const MAHJONG_STATS = "MahjongStats";

export interface Stats {
  readonly layout: string;
  readonly played: number;
  readonly won: number;
  /** Wins without a shuffle. */
  readonly clean: number;
  readonly streak: number;
  readonly bestStreak: number;
}

export function empty(layout: string): Stats {
  return { layout, played: 0, won: 0, clean: 0, streak: 0, bestStreak: 0 };
}

/** What happened between session `a` and session `b`, for the statistics, in order. */
export type Outcome =
  | { readonly kind: "played"; readonly layout: string }
  | { readonly kind: "won"; readonly layout: string; readonly shuffles: number }
  | { readonly kind: "lost"; readonly layout: string };

export function outcomes(a: Session, b: Session): Outcome[] {
  const out: Outcome[] = [];
  const sameGame = a.layout === b.layout && a.seed === b.seed;
  if (!sameGame) {
    // A new game: the one left ends a run of wins if it was played and not won.
    if (a.played && !a.won) out.push({ kind: "lost", layout: a.layout.id });
    if (b.played) out.push({ kind: "played", layout: b.layout.id });
    if (b.won) out.push({ kind: "won", layout: b.layout.id, shuffles: b.board.shuffles });
    return out;
  }
  if (!a.played && b.played) out.push({ kind: "played", layout: b.layout.id });
  if (!a.won && b.won) out.push({ kind: "won", layout: b.layout.id, shuffles: b.board.shuffles });
  return out;
}

/** `stats` after `o`, which must be for its layout. */
export function record(stats: Stats, o: Outcome): Stats {
  switch (o.kind) {
    case "played":
      return { ...stats, played: stats.played + 1 };
    case "won": {
      const streak = stats.streak + 1;
      return {
        ...stats,
        won: stats.won + 1,
        clean: stats.clean + (o.shuffles === 0 ? 1 : 0),
        streak,
        bestStreak: Math.max(stats.bestStreak, streak),
      };
    }
    case "lost":
      return { ...stats, streak: 0 };
  }
}

/** A MahjongStats document's `data` as Stats, or null if it isn't one. */
export function statsOf(data: Record<string, unknown>): Stats | null {
  const count = (x: unknown) => (typeof x === "number" && Number.isInteger(x) && x >= 0 ? x : null);
  const { layout } = data;
  const [played, won, clean, streak, bestStreak] = [data.played, data.won, data.clean, data.streak, data.bestStreak].map(count);
  if (typeof layout !== "string") return null;
  if (played === null || won === null || clean === null || streak === null || bestStreak === null) return null;
  return { layout, played, won, clean, streak, bestStreak };
}

/** A share of games won, as a whole percentage: "0%" with none played. */
export function winRate(s: Stats): string {
  return `${s.played === 0 ? 0 : Math.round((100 * s.won) / s.played)}%`;
}
