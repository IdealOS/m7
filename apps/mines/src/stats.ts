// Statistics for each mode and size: games played and won, the best time, and
// the run of wins. They change when a game gets its first cell opened (played),
// when it's won or lost, and when one that was neither is left for another (the
// run of wins ends). A win with help (an opening taken back, or a hint) counts as won, but
// not for the best time or the run.

import type { Session } from "./session.ts";

export const MINES_STATS = "MinesStats";

export interface Stats {
  readonly mode: string;
  readonly size: string;
  readonly played: number;
  readonly won: number;
  /** Wins with help, among those won. */
  readonly assisted: number;
  /** The quickest win without help, in ms; 0 before the first. */
  readonly best: number;
  readonly streak: number;
  readonly bestStreak: number;
}

export interface Key {
  readonly mode: string;
  readonly size: string;
}

export function empty(key: Key): Stats {
  return { mode: key.mode, size: key.size, played: 0, won: 0, assisted: 0, best: 0, streak: 0, bestStreak: 0 };
}

export const keyText = (k: Key): string => `${k.mode}/${k.size}`;

/** The mode and size a session's statistics go under. */
export function keyOf(s: Session): Key {
  return { mode: s.game.mode.id, size: s.game.size.id };
}

/** What happened to the game under `key`, for the statistics. */
export type Outcome = Key &
  ({ readonly kind: "played" } | { readonly kind: "won"; readonly time: number; readonly assisted: boolean } | { readonly kind: "lost" });

/** What happened between session `a` and session `b`, in order; `time` is how
 * long the game took to get there, in ms. */
export function outcomes(a: Session, b: Session, time: number): Outcome[] {
  if (a.game !== b.game) {
    // A new game: the one left ends a run of wins if it was played and not finished.
    return a.played && !a.won && !a.lost ? [{ ...keyOf(a), kind: "lost" }] : [];
  }
  const out: Outcome[] = [];
  const key = keyOf(b);
  if (!a.played && b.played) out.push({ ...key, kind: "played" });
  if (!a.lost && b.lost && !b.won) out.push({ ...key, kind: "lost" });
  if (!a.won && b.won) out.push({ ...key, kind: "won", time, assisted: b.assisted });
  return out;
}

/** `stats` after `o`, which must be for its mode and size. */
export function record(stats: Stats, o: Outcome): Stats {
  switch (o.kind) {
    case "played":
      return { ...stats, played: stats.played + 1 };
    case "won": {
      const won = stats.won + 1;
      if (o.assisted) return { ...stats, won, assisted: stats.assisted + 1 };
      const streak = stats.streak + 1;
      return {
        ...stats,
        won,
        best: stats.best === 0 ? o.time : Math.min(stats.best, o.time),
        streak,
        bestStreak: Math.max(stats.bestStreak, streak),
      };
    }
    case "lost":
      return { ...stats, streak: 0 };
  }
}

/** A MinesStats document's `data` as Stats, or null if it isn't one. */
export function statsOf(data: Record<string, unknown>): Stats | null {
  const count = (x: unknown) => (typeof x === "number" && Number.isFinite(x) && x >= 0 ? x : null);
  const { mode, size } = data;
  const [played, won, assisted, best, streak, bestStreak] = [data.played, data.won, data.assisted, data.best, data.streak, data.bestStreak].map(count);
  if (typeof mode !== "string" || typeof size !== "string") return null;
  if (played === null || won === null || assisted === null || best === null || streak === null || bestStreak === null) return null;
  return { mode, size, played, won, assisted, best, streak, bestStreak };
}

/** A share of games won, as a whole percentage: "0%" with none played. */
export function winRate(s: Stats): string {
  return `${s.played === 0 ? 0 : Math.round((100 * s.won) / s.played)}%`;
}

/** A time as a clock shows it: "0:07", "12:30", "1:02:03". */
export function timeText(ms: number): string {
  const t = Math.floor(ms / 1000);
  const two = (n: number) => String(n).padStart(2, "0");
  const [h, m, s] = [Math.floor(t / 3600), Math.floor(t / 60) % 60, t % 60];
  return h > 0 ? `${h}:${two(m)}:${two(s)}` : `${m}:${two(s)}`;
}
