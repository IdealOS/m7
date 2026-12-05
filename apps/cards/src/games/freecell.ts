// FreeCell: every card dealt face up into eight piles, four free cells that
// each hold one card, and four foundations built up by suit. Runs that descend
// in alternating colours move together, as long as there are enough free cells
// and empty piles to have moved them one at a time.

import { deck, shuffle } from "../cards.ts";
import {
  alternating,
  fitsFoundation,
  indexes,
  moving,
  type Pile,
  type Place,
  type Rules,
  safeToFoundation,
  top,
  up,
} from "../game.ts";

// Piles: 0-3 cells, 4-7 foundations, 8-15 tableau.

/** The most cards that can move at once to pile `to`, with this many free cells
 * and empty piles (an empty target doesn't count). */
export function mostThatMove(s: { piles: readonly Pile[] }, to: number): number {
  const cells = indexes({ piles: s.piles, moves: 0 }, "cell").filter((i) => s.piles[i].cards.length === 0).length;
  const empty = s.piles.filter((p, i) => p.kind === "tableau" && p.cards.length === 0 && i !== to).length;
  return (cells + 1) * 2 ** empty;
}

export const freecell: Rules = {
  id: "freecell",
  name: "FreeCell",
  columns: 8,
  variants: [],

  deal(seed) {
    const cards = shuffle(deck(), seed);
    const piles: Pile[] = [
      ...Array.from({ length: 4 }, (): Pile => ({ kind: "cell", cards: [] })),
      ...Array.from({ length: 4 }, (): Pile => ({ kind: "foundation", cards: [] })),
    ];
    for (let i = 0; i < 8; i++) {
      piles.push({ kind: "tableau", cards: up(cards.filter((_, j) => j % 8 === i)) });
    }
    return { piles, moves: 0 };
  },

  places() {
    const out: Place[] = [];
    for (let i = 0; i < 8; i++) out.push({ column: i, row: 0, fan: "none" });
    for (let i = 0; i < 8; i++) out.push({ column: i, row: 1, fan: "down" });
    return out;
  },

  canPick(s, pile, index) {
    const p = s.piles[pile];
    const last = p.cards.length - 1;
    if (p.kind === "tableau") return index <= last && alternating(p.cards.slice(index));
    return p.kind === "cell" && index === last && last >= 0;
  },

  canDrop(s, m) {
    const to = s.piles[m.to];
    const cards = moving(s, m);
    const first = cards[0]?.card;
    if (!first || m.from === m.to) return false;
    if (to.kind === "foundation") return cards.length === 1 && fitsFoundation(first, to);
    if (to.kind === "cell") return cards.length === 1 && to.cards.length === 0;
    if (to.kind !== "tableau" || cards.length > mostThatMove(s, m.to)) return false;
    const t = top(to);
    return !t || alternating([t, ...cards]);
  },

  settle: (s) => s,

  dealStock: () => null,

  autoplay: (s) => safeToFoundation(s, ["cell", "tableau"]),

  won: (s) => s.piles.every((p) => p.kind !== "foundation" || p.cards.length === 13),
};
