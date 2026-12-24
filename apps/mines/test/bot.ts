// Bots that play Night Garden, to see how hard it is. Each opens every cell it
// can be sure costs nothing, and with none left, the one that looks cheapest,
// drinking tea when a fright could be its last.

import { type Board, emptyBoard, type Game, makeGame, reveal, status } from "../src/board.ts";
import { drink, TOP } from "../src/garden.ts";
import { garden, type Size } from "../src/modes.ts";
import { random } from "../src/random.ts";
import { Solver } from "../src/solver.ts";

export interface Player {
  /** Whether it reasons with several numbers at once, or only one at a time. */
  readonly careful: boolean;
  /** How often, after a safe move, it opens a cell without thinking. */
  readonly slips: number;
}
export const CAREFUL: Player = { careful: true, slips: 0 };
export const SIMPLE: Player = { careful: false, slips: 0 };
export const CARELESS: Player = { careful: false, slips: 0.05 };

/** Play `seed` out, and return the board it ends on. */
export function play(size: Size, seed: number, player: Player): Board {
  const game: Game = makeGame(garden, size, seed, false);
  const { count, neighbors } = game.topology;
  const cells = Array.from({ length: count }, (_, i) => i);
  const next = random(seed + 1);
  let b = reveal(game, emptyBoard(game), (size.rows >> 1) * size.cols + (size.cols >> 1))!;
  const { mines, numbers } = b.field!;
  const solver = new Solver(game.topology, numbers, mines.reduce((x, y) => x + y, 0), false, TOP, { tries: 300 });
  const known = new Set<number>();
  const see = () => {
    for (const c of cells) {
      if (!b.open[c] || known.has(c)) continue;
      known.add(c);
      solver.open(c, mines[c]);
    }
  };
  const open = (cell: number) => {
    b = reveal(game, b, cell) ?? b;
    see();
  };
  const sip = () => {
    const after = drink(b);
    if (after) b = after;
    return after !== null;
  };
  const cost = (level: number) => (level > b.you!.level ? level : 0);
  see();
  while (status(b) === "playing") {
    if (player.careful) solver.run();
    else solver.single();
    const free = cells.filter((c) => !b.open[c] && cost(solver.most[c]) === 0);
    for (const c of free) if (status(b) === "playing" && !b.open[c]) open(c);
    if (free.length > 0) {
      const edge = cells.filter((c) => !b.open[c] && neighbors(c).some((n) => b.open[n]));
      if (next() < player.slips && edge.length > 0 && status(b) === "playing") open(edge[Math.floor(next() * edge.length)]);
      continue;
    }
    // What a cell looks to hold: the least any number by it leaves for each cell
    // round it, or with no number by it, the average of what's closed.
    const { level, hearts } = b.you!;
    const shut = cells.filter((c) => !b.open[c]);
    const average = shut.reduce((sum, c) => sum + mines[c], 0) / shut.length;
    const guess = (c: number): number => {
      const [least, most] = [solver.least[c], solver.most[c]];
      if (least === most) return cost(most);
      const near = neighbors(c).filter((n) => b.open[n]).map((n) => solver.need(n) / neighbors(n).filter((x) => solver.state[x] === 0).length);
      const looks = Math.max(least, Math.min(most, near.length > 0 ? Math.min(...near) : average));
      return Math.max(0, looks - level * 0.6) + (cost(most) >= hearts ? (5 * looks) / TOP : 0) + 0.2;
    };
    const worth = (c: number) => guess(c) - (0.15 * Math.max(solver.least[c], 1)) / level;
    const best = shut.map((c) => ({ c, worth: worth(c) })).reduce((x, y) => (y.worth < x.worth ? y : x)).c;
    while (b.you!.hearts <= cost(solver.most[best]) && sip());
    open(best);
    while (b.you!.hearts > 0 && b.you!.hearts <= 2 && sip());
  }
  return b;
}
