// Scorpion: seven piles of seven, the first four with three cards face down.
// Build down by suit; any face-up card moves with whatever is on it, and only a
// king fills an empty pile. A full run, king to ace, is put away by itself. The
// last three cards are the stock, dealt once onto the first three piles.

import { deck, shuffle } from "../cards.ts";
import {
  down,
  foundationsFull,
  moving,
  type Pile,
  type Place,
  putAwayRuns,
  type Rules,
  top,
  turnUp,
  up,
} from "../game.ts";

// Piles: 0 stock, 1-4 foundations (finished runs), 5-11 tableau.
const STOCK = 0;

export const scorpion: Rules = {
  id: "scorpion",
  name: "Scorpion",
  summary: "Build down by suit, moving any face-up card with everything on top of it, to make four runs from king to ace.",
  howTo: [
    "Make four runs from king down to ace, each in one suit. A finished run is put away by itself.",
    "Seven piles of seven are dealt; the first four have three cards face down. Put any face-up card on the card a rank higher of its own suit, and the cards on top of it go with it, in order or not. Only a king goes in an empty pile. A face-down card turns over when it's uncovered.",
    "The last three cards are the stock. Click it once to deal them onto the first three piles.",
  ],
  columns: 7,
  variants: [],

  deal(seed) {
    const cards = shuffle(deck(), seed);
    const piles: Pile[] = [
      { kind: "stock", cards: down(cards.slice(49)) },
      ...Array.from({ length: 4 }, (): Pile => ({ kind: "foundation", cards: [] })),
    ];
    for (let i = 0; i < 7; i++) {
      const pile = cards.slice(i * 7, i * 7 + 7);
      const hidden = i < 4 ? 3 : 0;
      piles.push({ kind: "tableau", cards: [...down(pile.slice(0, hidden)), ...up(pile.slice(hidden))] });
    }
    return { piles, moves: 0 };
  },

  places() {
    const out: Place[] = [{ column: 0, row: 0, fan: "none" }];
    for (let i = 0; i < 4; i++) out.push({ column: 3 + i, row: 0, fan: "none" });
    for (let i = 0; i < 7; i++) out.push({ column: i, row: 1, fan: "down" });
    return out;
  },

  canPick(s, pile, index) {
    const p = s.piles[pile];
    return p.kind === "tableau" && p.cards[index]?.up === true;
  },

  canDrop(s, m) {
    const to = s.piles[m.to];
    const first = moving(s, m)[0]?.card;
    if (!first || m.from === m.to || to.kind !== "tableau") return false;
    const t = top(to);
    if (!t) return first.rank === 13;
    return t.up && t.card.suit === first.suit && t.card.rank === first.rank + 1;
  },

  settle: (s) => turnUp(putAwayRuns(s)),

  dealStock(s) {
    const stock = s.piles[STOCK].cards;
    if (stock.length === 0) return null;
    const firsts = s.piles.flatMap((p, i) => (p.kind === "tableau" ? [i] : [])).slice(0, stock.length);
    const piles = s.piles.map((p, i) => {
      if (i === STOCK) return { ...p, cards: [] };
      const k = firsts.indexOf(i);
      return k < 0 ? p : { ...p, cards: [...p.cards, { card: stock[stock.length - 1 - k].card, up: true }] };
    });
    return { piles, moves: s.moves + 1 };
  },

  autoplay: () => null,

  won: foundationsFull,
};
