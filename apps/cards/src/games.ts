// The games, in the order the menu lists them.

import type { Rules } from "./game.ts";
import { fortyThieves } from "./games/fortythieves.ts";
import { freecell } from "./games/freecell.ts";
import { golf } from "./games/golf.ts";
import { klondike } from "./games/klondike.ts";
import { pyramid } from "./games/pyramid.ts";
import { scorpion } from "./games/scorpion.ts";
import { spider } from "./games/spider.ts";
import { russian, yukon } from "./games/yukon.ts";

export const GAMES: readonly Rules[] = [klondike, freecell, spider, yukon, russian, scorpion, fortyThieves, golf, pyramid];

export function gameNamed(name: string): Rules {
  return GAMES.find((g) => g.name === name) ?? GAMES[0];
}
