// Spider: two decks in ten piles. Build down in any suit, but only a run of one
// suit moves together; a full run, king to ace, is put away by itself. The
// stock deals a card onto every pile, once none is empty. One suit is the
// gentlest; two and four are harder.

import { deck, type Suit, shuffle } from "../cards.ts";
import {
  down,
  foundationsFull,
  moving,
  type Pile,
  type Place,
  putAwayRuns,
  type Rules,
  sameSuit,
  type State,
  top,
  turnUp,
  up,
} from "../game.ts";

// Piles: 0 stock, 1-8 foundations (finished runs), 9-18 tableau.
const STOCK = 0;

function suitsOf(variant: string): Suit[] {
  if (variant === "4") return ["S", "H", "D", "C"];
  if (variant === "2") return ["S", "H"];
  return ["S"];
}

/** Two decks' worth of `suits`: 104 cards. */
export function cards(variant: string) {
  const suits = suitsOf(variant);
  const copies = 8 / suits.length;
  return Array.from({ length: copies }, (_, i) => deck(suits, i + 1)).flat();
}

export const spider: Rules = {
  id: "spider",
  name: "Spider",
  summary: "Two decks in ten piles. Build runs from king down to ace in one suit, and each finished run clears away.",
  howTo: [
    "Make eight runs from king down to ace, each in one suit. A finished run is put away by itself.",
    "Two decks are dealt into ten piles, with the top card of each face up. Put a card on any card a rank higher, whatever its suit, but only a run in one suit moves together. Any card or run goes in an empty pile. A face-down card turns over when it's uncovered.",
    "Click the stock to deal one more card onto every pile. It won't deal while a pile is empty.",
  ],
  columns: 10,
  variants: [
    { name: "1", label: "One suit", howTo: "One suit: every card is a spade, so every run is in one suit. The easiest." },
    { name: "2", label: "Two suits", howTo: "Two suits: spades and hearts. Mixed runs can be built but not moved together." },
    { name: "4", label: "Four suits", howTo: "Four suits: all four suits. Much the hardest." },
  ],

  deal(seed, variant) {
    const all = shuffle(cards(variant), seed);
    const piles: Pile[] = [
      { kind: "stock", cards: [] },
      ...Array.from({ length: 8 }, (): Pile => ({ kind: "foundation", cards: [] })),
    ];
    let at = 0;
    for (let i = 0; i < 10; i++) {
      const n = i < 4 ? 6 : 5;
      const pile = all.slice(at, at + n);
      at += n;
      piles.push({ kind: "tableau", cards: [...down(pile.slice(0, -1)), ...up(pile.slice(-1))] });
    }
    piles[STOCK] = { kind: "stock", cards: down(all.slice(at)) };
    return { piles, moves: 0 };
  },

  places() {
    const out: Place[] = [{ column: 0, row: 0, fan: "none" }];
    for (let i = 0; i < 8; i++) out.push({ column: 2 + i, row: 0, fan: "none" });
    for (let i = 0; i < 10; i++) out.push({ column: i, row: 1, fan: "down" });
    return out;
  },

  canPick(s, pile, index) {
    const p = s.piles[pile];
    return p.kind === "tableau" && index < p.cards.length && sameSuit(p.cards.slice(index));
  },

  canDrop(s, m) {
    const to = s.piles[m.to];
    const first = moving(s, m)[0]?.card;
    if (!first || m.from === m.to || to.kind !== "tableau") return false;
    const t = top(to);
    return !t || t.card.rank === first.rank + 1;
  },

  settle: (s) => turnUp(putAwayRuns(s)),

  dealStock(s) {
    const stock = s.piles[STOCK].cards;
    const tableaus = s.piles.filter((p) => p.kind === "tableau");
    if (stock.length < tableaus.length || tableaus.some((p) => p.cards.length === 0)) return null;
    let k = 0;
    const piles = s.piles.map((p, i) => {
      if (i === STOCK) return { ...p, cards: stock.slice(0, -tableaus.length) };
      if (p.kind !== "tableau") return p;
      const card = stock[stock.length - 1 - k++].card;
      return { ...p, cards: [...p.cards, { card, up: true }] };
    });
    return { piles, moves: s.moves + 1 };
  },

  autoplay: () => null,

  won: foundationsFull,
};
