// Night Garden: the garden is overrun, and you go out with a lantern to send
// everyone home. Its cells hide creatures of eight levels in place of mines, and a
// number is the sum of the levels round a cell. A creature at or below your own
// level leaves for nothing; a bigger one leaves too, but the fright costs as many
// hearts as its level. Each gives its level as experience, which raises yours. The
// night is won when every creature has gone home, and lost with the last heart.
//
// The numbers here and the sizes in modes.ts were set with the bots in
// test/bot.ts, which play many seeds; test/garden.test.ts holds them to it.

import type { Board, Field, Game } from "./board.ts";
import type { Night } from "./modes.ts";
import { shuffled } from "./random.ts";
import type { Topology } from "./topology.ts";

/** The creatures, by level: the first is level 1. */
export const CREATURES = ["Aphid", "Ant", "Snail", "Beetle", "Toad", "Mole", "Goose", "Badger"] as const;
export const TOP = CREATURES.length;

/** The image of a creature, or of a flask of tea, in assets/. */
export const creatureFile = (level: number): string => `${CREATURES[level - 1].toLowerCase()}.png`;
export const TEA_FILE = "tea.png";

/** How many cells hold a flask of tea, and the hearts one gives back. */
export const FLASKS = 4;
export const TEA_HEARTS = 3;
/** The hearts given back on reaching a level, which also makes room for one more. */
const LEVEL_HEARTS = 2;

/** How the player stands. */
export interface You {
  readonly level: number;
  readonly hearts: number;
  readonly mostHearts: number;
  readonly xp: number;
  /** Flasks in the bag. */
  readonly tea: number;
}

export const START: You = { level: 1, hearts: 8, mostHearts: 8, xp: 0, tea: 0 };

/** The experience the next level takes, or null at the top one. */
export const nextLevel = (night: Night, you: You): number | null => (you.level < TOP ? night.xp[you.level - 1] : null);

/** Put the creatures and the tea in the cells that aren't `clear`. */
export function layGarden(topology: Topology, night: Night, clear: ReadonlySet<number>, next: () => number): Pick<Field, "mines" | "tea"> {
  const free = shuffled(Array.from({ length: topology.count }, (_, i) => i), next).filter((c) => !clear.has(c));
  const mines = Array<number>(topology.count).fill(0);
  const levels = night.counts.flatMap((n, i) => Array<number>(n).fill(i + 1));
  levels.forEach((level, i) => (mines[free[i]] = level));
  return { mines, tea: free.slice(levels.length, levels.length + FLASKS) };
}

/** `you` after meeting a creature of `level`. */
function meet(night: Night, you: You, level: number): You {
  const hearts = level > you.level ? Math.max(0, you.hearts - level) : you.hearts;
  let now = { ...you, hearts, xp: you.xp + level };
  if (hearts === 0) return now;
  for (let need = nextLevel(night, now); need !== null && now.xp >= need; need = nextLevel(night, now)) {
    const mostHearts = now.mostHearts + 1;
    now = { ...now, level: now.level + 1, mostHearts, hearts: Math.min(mostHearts, now.hearts + LEVEL_HEARTS) };
  }
  return now;
}

/** `b` with `cells` opened, one after another, and the cells round every 0 among
 * them, and so on, until the hearts run out. */
export function walk(game: Game, night: Night, b: Board, field: Field, cells: readonly number[]): Board {
  const open = [...b.open];
  const flags = [...b.flags];
  let { left, exploded } = b;
  let you = b.you!;
  const todo = [...cells].reverse();
  while (todo.length > 0) {
    const cell = todo.pop()!;
    if (open[cell]) continue;
    const level = field.mines[cell];
    if (level > 0) {
      you = meet(night, you, level);
      if (you.hearts === 0) {
        exploded = cell;
        break;
      }
      left--;
    }
    if (field.tea.includes(cell)) you = { ...you, tea: you.tea + 1 };
    open[cell] = true;
    flags[cell] = 0;
    if (field.numbers[cell] === 0) todo.push(...game.topology.neighbors(cell));
  }
  return { ...b, field, open, flags, left, exploded, you };
}

/** Drink a flask; null with none, or nothing to mend. */
export function drink(b: Board): Board | null {
  const { you } = b;
  if (!you || you.tea === 0 || you.hearts === you.mostHearts || b.exploded !== null || b.left === 0) return null;
  return { ...b, you: { ...you, tea: you.tea - 1, hearts: Math.min(you.mostHearts, you.hearts + TEA_HEARTS) } };
}

/** How many creatures of each level haven't gone home. */
export function stillOut(night: Night, b: Board): number[] {
  const out = [...night.counts];
  b.field?.mines.forEach((level, cell) => {
    if (level > 0 && b.open[cell]) out[level - 1]--;
  });
  return out;
}

/** What going from board `a` to `b` did, in a few words, if it cost hearts. */
export function fright(a: Board, b: Board): string | null {
  if (!a.you || !b.you || !b.field) return null;
  const { mines } = b.field;
  const met = mines.filter((level, cell) => level > a.you!.level && ((b.open[cell] && !a.open[cell]) || b.exploded === cell));
  if (met.length === 0) return null;
  const biggest = Math.max(...met);
  const name = CREATURES[biggest - 1].toLowerCase();
  return `${/^[aeiou]/.test(name) ? "An" : "A"} ${name}! That cost ${met.length > 1 ? "hearts" : `${biggest} hearts`}.`;
}
