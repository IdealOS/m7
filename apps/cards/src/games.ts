// The games, in the order the menu lists them.

import type { Rules } from "./game.ts";
import { freecell } from "./games/freecell.ts";
import { klondike } from "./games/klondike.ts";
import { spider } from "./games/spider.ts";

export const GAMES: readonly Rules[] = [klondike, freecell, spider];

export function gameNamed(name: string): Rules {
  return GAMES.find((g) => g.name === name) ?? GAMES[0];
}
