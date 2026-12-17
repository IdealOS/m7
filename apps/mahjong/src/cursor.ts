// Playing from the keyboard: a cursor on a free tile (only those can be
// taken), moved with the arrow keys to the nearest free tile that way, and the
// keys that act where it is or on the game.

import type { KeyEvent } from "@idealos/sdk";

import { type Board, freeTiles } from "./board.ts";
import type { Layout } from "./layouts.ts";
import type { Action } from "./session.ts";

export type Direction = "left" | "right" | "up" | "down";

/** Where a spot's tile shows, in half tiles: higher layers sit up and to the left. */
function centre(layout: Layout, spot: number): [number, number] {
  const { x, y, z } = layout.spots[spot];
  return [x + 1 - z * 0.25, y + 1 - z * 0.25];
}

/** The free tile nearest `from` in direction `dir`, favouring ones in line with
 * it; with no direction, the free tile nearest `from`, or the top left one if
 * `from` is null. Null when there's no such tile. */
export function nearest(layout: Layout, board: Board, from: number | null, dir: Direction | null): number | null {
  const free = freeTiles(layout, board);
  const [hx, hy] = from === null ? [-100, -100] : centre(layout, from);
  let best: number | null = null;
  let bestScore = Infinity;
  for (const i of free) {
    if (i === from) continue;
    const [cx, cy] = centre(layout, i);
    const across = cx - hx;
    const down = cy - hy;
    let score: number;
    if (dir === null) {
      score = Math.hypot(across, down);
    } else {
      const [ahead, aside] = dir === "left" ? [-across, down] : dir === "right" ? [across, down] : dir === "up" ? [-down, across] : [down, across];
      if (ahead < 0.01) continue;
      score = ahead + 3 * Math.abs(aside);
    }
    if (score < bestScore) [best, bestScore] = [i, score];
  }
  return best;
}

const ARROWS: Record<string, Direction> = { ArrowLeft: "left", ArrowRight: "right", ArrowUp: "up", ArrowDown: "down" };

/** What key `e` does in a game, if anything. (Undo and the rest with keys of
 * the user's choosing are the window's `actions`.) */
export function keyAction(e: KeyEvent): Action | null {
  if (e.mods.logo || e.mods.ctrl || e.mods.alt) return null;
  const key = e.key.toLowerCase();
  const dir = ARROWS[e.key];
  if (dir) return { type: "cursor", dir };
  if (key === " " || key === "enter") return { type: "press" };
  if (key === "escape") return { type: "deselect" };
  if (key === "h") return { type: "hint" };
  if (key === "s") return { type: "shuffle" };
  return null;
}
