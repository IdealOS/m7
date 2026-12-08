// Golf: seven piles of five, all face up. Play the top card of any pile onto the
// discard pile if it's one higher or lower than the discard's top card. When
// nothing plays, deal the next stock card onto the discard. Clear every pile
// to win. A king and an ace don't follow each other.

import { deck, shuffle } from "../cards.ts";
import { down, moving, type Pile, type Place, type Rules, type State, top, up } from "../game.ts";

// Piles: 0 stock, 1 discard (a foundation: double-clicking a card plays it there), 2-8 tableau.
const STOCK = 0;
const DISCARD = 1;


export const golf: Rules = {
  id: "golf",
  name: "Golf",
  summary: "Clear the seven piles onto the discard pile, a rank up or down at a time. Quick to play.",
  howTo: [
    "Clear all seven piles onto the discard pile at the top.",
    "Play the top card of any pile onto the discard pile if it's a rank higher or lower than the discard's top card, whatever its suit: a 7 goes on a 6 or an 8. A king and an ace don't follow each other.",
    "When nothing plays, click the stock to deal its next card onto the discard pile. The stock goes through only once.",
  ],
  columns: 7,
  variants: [],

  deal(seed) {
    const cards = shuffle(deck(), seed);
    const piles: Pile[] = [
      { kind: "stock", cards: down(cards.slice(36)) },
      // The discard starts with one card from the stock.
      { kind: "foundation", cards: up(cards.slice(35, 36)) },
    ];
    for (let i = 0; i < 7; i++) piles.push({ kind: "tableau", cards: up(cards.slice(i * 5, i * 5 + 5)) });
    return { piles, moves: 0 };
  },

  places() {
    const out: Place[] = [
      { column: 0, row: 0, fan: "none" },
      { column: 1, row: 0, fan: "none" },
    ];
    for (let i = 0; i < 7; i++) out.push({ column: i, row: 1, fan: "down" });
    return out;
  },

  canPick(s, pile, index) {
    const p = s.piles[pile];
    return p.kind === "tableau" && index === p.cards.length - 1 && index >= 0;
  },

  canDrop(s, m) {
    const cards = moving(s, m);
    const first = cards[0]?.card;
    const t = top(s.piles[DISCARD]);
    if (!first || !t || m.to !== DISCARD || cards.length !== 1) return false;
    return Math.abs(first.rank - t.card.rank) === 1;
  },

  settle: (s) => s,

  dealStock(s): State | null {
    const stock = s.piles[STOCK].cards;
    const last = stock[stock.length - 1];
    if (!last) return null;
    const piles = [...s.piles];
    piles[STOCK] = { kind: "stock", cards: stock.slice(0, -1) };
    piles[DISCARD] = { kind: "foundation", cards: [...s.piles[DISCARD].cards, { card: last.card, up: true }] };
    return { piles, moves: s.moves + 1 };
  },

  autoplay: () => null,

  won: (s) => s.piles.every((p) => p.kind !== "tableau" || p.cards.length === 0),
};
