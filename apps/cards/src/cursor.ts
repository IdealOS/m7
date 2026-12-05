// Playing from the keyboard: a cursor on one card (or an empty pile's place),
// moved with the arrow keys, and the keys that act where it is. Up and down
// first step through a fanned pile's face-up cards, then go to the pile above or
// below; left and right go to the nearest pile that way. Which pile is nearest
// comes from where the rules place the piles, so every game's table works.

import type { KeyEvent } from "@idealos/sdk";

import type { Place, State } from "./game.ts";
import type { Action, Selection } from "./session.ts";

export type Direction = "left" | "right" | "up" | "down";

/** Where the cursor goes on a pile it lands on: its top card, or its place if empty. */
const top = (s: State, pile: number): Selection => ({ pile, index: Math.max(0, s.piles[pile].cards.length - 1) });

/** Where the cursor starts: on the picked-up cards, else the first tableau pile with cards. */
export function home(s: State, selected: Selection | null): Selection {
  if (selected) return selected;
  const pile = s.piles.findIndex((p) => p.kind === "tableau" && p.cards.length > 0);
  return top(s, Math.max(0, pile));
}

/** `cursor` kept on its pile after a change: on the same card if it's still
 * there and face up, else the pile's top card (an undo can turn the card under
 * the cursor back over). */
export function clamp(s: State, cursor: Selection): Selection {
  const pile = s.piles[cursor.pile] ? cursor.pile : 0;
  const index = Math.min(cursor.index, top(s, pile).index);
  return s.piles[pile].cards[index]?.up === false ? top(s, pile) : { pile, index };
}

/** The cursor moved one step `dir`, or left where it is if there's nowhere to go. */
export function move(s: State, places: readonly Place[], cursor: Selection, dir: Direction): Selection {
  const { pile, index } = cursor;
  if (places[pile]?.fan === "down") {
    const cards = s.piles[pile].cards;
    if (dir === "up" && index > 0 && cards[index - 1].up) return { pile, index: index - 1 };
    if (dir === "down" && index < cards.length - 1) return { pile, index: index + 1 };
  }
  const to = nearest(places, pile, dir);
  return to === null ? cursor : top(s, to);
}

/** The pile nearest `from` in direction `dir`, favouring ones in line with it. */
function nearest(places: readonly Place[], from: number, dir: Direction): number | null {
  const here = places[from];
  if (!here) return null;
  let best: number | null = null;
  let bestScore = Infinity;
  places.forEach((p, i) => {
    const across = p.column - here.column;
    const down = p.row - here.row;
    const [ahead, aside] = dir === "left" ? [-across, down] : dir === "right" ? [across, down] : dir === "up" ? [-down, across] : [down, across];
    if (i === from || ahead < 0.01) return;
    const score = ahead + 3 * Math.abs(aside);
    if (score < bestScore) [best, bestScore] = [i, score];
  });
  return best;
}

const ARROWS: Record<string, Direction> = { ArrowLeft: "left", ArrowRight: "right", ArrowUp: "up", ArrowDown: "down" };

/** What key `e` does in a game, if anything. */
export function keyAction(e: KeyEvent): Action | null {
  const command = e.mods.logo || e.mods.ctrl;
  const key = e.key.toLowerCase();
  if (command) {
    if (key === "z") return { type: e.mods.shift ? "redo" : "undo" };
    return null;
  }
  if (e.mods.alt) return null;
  const dir = ARROWS[e.key];
  if (dir) return { type: "cursor", dir };
  if (key === " " || key === "enter") return { type: "press" };
  if (key === "escape") return { type: "deselect" };
  if (key === "d") return { type: "deal" };
  return null;
}
