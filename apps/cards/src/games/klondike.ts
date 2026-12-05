// Klondike, the solitaire most people know: build four suits up from the aces,
// moving runs that descend in alternating colours across seven tableau piles;
// kings start empty piles. The stock deals one card, or three, to the waste,
// and turns over as often as needed.

import { deck, shuffle } from "../cards.ts";
import {
  alternating,
  down,
  fitsFoundation,
  moving,
  type Pile,
  type Place,
  type Rules,
  safeToFoundation,
  type State,
  top,
  turnUp,
  up,
} from "../game.ts";

// Piles: 0 stock, 1 waste, 2-5 foundations, 6-12 tableau.
const STOCK = 0;
const WASTE = 1;

function draws(variant: string): number {
  return variant === "draw3" ? 3 : 1;
}

export const klondike: Rules = {
  id: "klondike",
  name: "Klondike",
  columns: 7,
  variants: [
    { name: "draw1", label: "Draw one" },
    { name: "draw3", label: "Draw three" },
  ],

  deal(seed) {
    const cards = shuffle(deck(), seed);
    const piles: Pile[] = [
      { kind: "stock", cards: [] },
      { kind: "waste", cards: [] },
      ...Array.from({ length: 4 }, (): Pile => ({ kind: "foundation", cards: [] })),
    ];
    let at = 0;
    for (let i = 0; i < 7; i++) {
      const pile = cards.slice(at, at + i + 1);
      at += i + 1;
      piles.push({ kind: "tableau", cards: [...down(pile.slice(0, -1)), ...up(pile.slice(-1))] });
    }
    piles[STOCK] = { kind: "stock", cards: down(cards.slice(at)) };
    return { piles, moves: 0 };
  },

  places(variant) {
    const out: Place[] = [
      { column: 0, row: 0, fan: "none" },
      { column: 1, row: 0, fan: draws(variant) === 3 ? "right" : "none", spread: 3 },
    ];
    for (let i = 0; i < 4; i++) out.push({ column: 3 + i, row: 0, fan: "none" });
    for (let i = 0; i < 7; i++) out.push({ column: i, row: 1, fan: "down" });
    return out;
  },

  canPick(s, pile, index) {
    const p = s.piles[pile];
    const last = p.cards.length - 1;
    switch (p.kind) {
      case "tableau":
        return index <= last && alternating(p.cards.slice(index));
      case "waste":
      case "foundation":
        return index === last && last >= 0;
      default:
        return false;
    }
  },

  canDrop(s, m) {
    const to = s.piles[m.to];
    const cards = moving(s, m);
    const first = cards[0]?.card;
    if (!first || m.from === m.to) return false;
    if (to.kind === "foundation") return cards.length === 1 && fitsFoundation(first, to);
    if (to.kind !== "tableau") return false;
    const t = top(to);
    if (!t) return first.rank === 13;
    return alternating([t, ...cards]);
  },

  settle: turnUp,

  dealStock(s, variant): State | null {
    const stock = s.piles[STOCK].cards;
    const waste = s.piles[WASTE].cards;
    if (stock.length === 0 && waste.length === 0) return null;
    const piles = [...s.piles];
    if (stock.length === 0) {
      // Turn the waste over to make the stock again.
      piles[STOCK] = { kind: "stock", cards: down([...waste].reverse().map((p) => p.card)) };
      piles[WASTE] = { kind: "waste", cards: [] };
    } else {
      const n = Math.min(draws(variant), stock.length);
      const dealt = stock.slice(-n).reverse();
      piles[STOCK] = { kind: "stock", cards: stock.slice(0, -n) };
      piles[WASTE] = { kind: "waste", cards: [...waste, ...up(dealt.map((p) => p.card))] };
    }
    return { piles, moves: s.moves + 1 };
  },

  autoplay: (s) => safeToFoundation(s, ["waste", "tableau"]),

  won: (s) => s.piles.every((p) => p.kind !== "foundation" || p.cards.length === 13),
};
