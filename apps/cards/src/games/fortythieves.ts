// Forty Thieves: two decks, forty cards face up in ten piles of four. Build down
// by suit, one card at a time; any card fills an empty pile. Eight foundations
// build up by suit from the aces. The stock deals one card to the waste and goes
// through once.

import { deck, SUITS, shuffle } from "../cards.ts";
import {
  down,
  fitsFoundation,
  foundationsFull,
  moving,
  type Pile,
  type Place,
  type Rules,
  safeBySuit,
  type State,
  top,
  up,
} from "../game.ts";

// Piles: 0 stock, 1 waste, 2-9 foundations, 10-19 tableau.
const STOCK = 0;
const WASTE = 1;

export const fortyThieves: Rules = {
  id: "fortythieves",
  name: "Forty Thieves",
  summary: "Two decks, moved one card at a time. Build down by suit and plan ahead, because runs don't move together.",
  howTo: [
    "Move all 104 cards of two decks to the eight foundations at the top, each built up in one suit from the ace to the king.",
    "Forty cards are dealt face up in ten piles of four. Put a card on the card a rank higher of its own suit, one card at a time: runs don't move together. Any card goes in an empty pile.",
    "Click the stock to deal a card onto the waste beside it; the waste's top card can be played. The stock goes through only once. Cards that can't be needed any more go up to the foundations by themselves.",
  ],
  columns: 10,
  variants: [],

  deal(seed) {
    const cards = shuffle([...deck(SUITS, 1), ...deck(SUITS, 2)], seed);
    const piles: Pile[] = [
      { kind: "stock", cards: down(cards.slice(40)) },
      { kind: "waste", cards: [] },
      ...Array.from({ length: 8 }, (): Pile => ({ kind: "foundation", cards: [] })),
    ];
    for (let i = 0; i < 10; i++) piles.push({ kind: "tableau", cards: up(cards.slice(i * 4, i * 4 + 4)) });
    return { piles, moves: 0 };
  },

  places() {
    const out: Place[] = [
      { column: 0, row: 0, fan: "none" },
      { column: 1, row: 0, fan: "none" },
    ];
    for (let i = 0; i < 8; i++) out.push({ column: 2 + i, row: 0, fan: "none" });
    for (let i = 0; i < 10; i++) out.push({ column: i, row: 1, fan: "down" });
    return out;
  },

  canPick(s, pile, index) {
    const p = s.piles[pile];
    return (p.kind === "tableau" || p.kind === "waste") && index === p.cards.length - 1 && index >= 0;
  },

  canDrop(s, m) {
    const to = s.piles[m.to];
    const cards = moving(s, m);
    const first = cards[0]?.card;
    if (!first || cards.length !== 1 || m.from === m.to) return false;
    if (to.kind === "foundation") return fitsFoundation(first, to);
    if (to.kind !== "tableau") return false;
    const t = top(to);
    return !t || (t.card.suit === first.suit && t.card.rank === first.rank + 1);
  },

  settle: (s) => s,

  dealStock(s): State | null {
    const stock = s.piles[STOCK].cards;
    const last = stock[stock.length - 1];
    if (!last) return null;
    const piles = [...s.piles];
    piles[STOCK] = { kind: "stock", cards: stock.slice(0, -1) };
    piles[WASTE] = { kind: "waste", cards: [...s.piles[WASTE].cards, { card: last.card, up: true }] };
    return { piles, moves: s.moves + 1 };
  },

  autoplay: (s) => safeBySuit(s, ["waste", "tableau"], 2),

  won: foundationsFull,
};
