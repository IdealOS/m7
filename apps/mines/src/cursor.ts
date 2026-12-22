// Playing from the keyboard: the arrows move a cursor from cell to cell, and
// Space or Enter does what a click there would.

import type { KeyEvent } from "@idealos/sdk";

import type { Action } from "./session.ts";
import type { Direction } from "./topology.ts";

const ARROWS: Record<string, Direction> = { ArrowLeft: "left", ArrowRight: "right", ArrowUp: "up", ArrowDown: "down" };

/** What key `e` does in a game, if anything: the cursor's keys. (Flag, New Game,
 * Undo and the rest are the window's `actions`, with keys from keymap.json or
 * the user's keymap.) */
export function keyAction(e: KeyEvent): Action | null {
  if (e.mods.logo || e.mods.ctrl || e.mods.alt) return null;
  const dir = ARROWS[e.key];
  if (dir) return { type: "cursor", dir };
  if (e.key === " " || e.key === "Enter") return { type: "pressCursor" };
  return null;
}
