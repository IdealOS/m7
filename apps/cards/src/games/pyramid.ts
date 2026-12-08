// Pyramid: 28 cards in a pyramid of seven rows, each row covering half of the
// two cards above it. Take away pairs of uncovered cards that add up to 13 (a
// jack is 11, a queen 12), and kings by themselves. The stock deals one card at
// a time to the waste, whose top card pairs too. Clear the pyramid to win.
//
// A pair is a move: drop one card on the other, and `settle` takes both away.

import { deck, shuffle } from "../cards.ts";
import { down, moving, type Pile, type Place, type Rules, type State, top, up } from "../game.ts";

// Piles: 0 stock, 1 waste, 2 discard (pairs taken away), 3-30 the pyramid, row
// by row from the top.
const STOCK = 0;
const WASTE = 1;
const DISCARD = 2;
const FIRST = 3;
const ROWS = 7;
/** How far down each pyramid row is from the one above, in table rows: about
 * half a card. */
const STEP = 0.45;

/** The pyramid pile at row `r`, position `k` (0 to `r`). */
export function at(r: number, k: number): number {
  return FIRST + (r * (r + 1)) / 2 + k;
}

/** Pile `pile`'s row and position, if it's in the pyramid. */
function rowOf(pile: number): { r: number; k: number } | null {
  if (pile < FIRST) return null;
  for (let r = 0; r < ROWS; r++) {
    const k = pile - at(r, 0);
    if (k >= 0 && k <= r) return { r, k };
  }
  return null;
}

/** Whether pile `pile`'s card can be played: it's in the pyramid with neither
 * card below it left, or it's the waste's top card. */
export function free(s: State, pile: number): boolean {
  if (s.piles[pile].cards.length === 0) return false;
  if (pile === WASTE) return true;
  const rk = rowOf(pile);
  if (!rk) return false;
  if (rk.r === ROWS - 1) return true;
  return s.piles[at(rk.r + 1, rk.k)].cards.length === 0 && s.piles[at(rk.r + 1, rk.k + 1)].cards.length === 0;
}

export const pyramid: Rules = {
  id: "pyramid",
  name: "Pyramid",
  summary: "Pair up uncovered cards that add up to 13 to take the pyramid apart.",
  howTo: [
    "Clear every card from the pyramid.",
    "Take away two uncovered cards that add up to 13 by putting one on the other: an ace counts 1, a jack 11 and a queen 12, so a 6 pairs with a 7 and an ace with a queen. A king is 13 by itself: put it on the discard pile at the top right. A card is uncovered once both cards of the row below that overlap it are gone.",
    "Click the stock to deal a card onto the waste beside it. The waste's top card pairs with an uncovered card of the pyramid.",
  ],
  columns: 7,
  // The top row and the pyramid's 1 + 6 × STEP rows, each a card and a gap
  // (1.1 card heights), then the bottom row's card: about 5 card heights.
  rows: 5.1,
  variants: [
    { name: "redeal", label: "Redeal the stock", howTo: "Redeal the stock: when the stock is empty, click it to turn the waste over and go through again, as often as you like." },
    { name: "once", label: "Stock once", howTo: "Stock once: the stock goes through only once. Harder." },
  ],

  deal(seed) {
    const cards = shuffle(deck(), seed);
    const piles: Pile[] = [
      { kind: "stock", cards: down(cards.slice(28)) },
      { kind: "waste", cards: [] },
      { kind: "foundation", cards: [] },
    ];
    for (let i = 0; i < 28; i++) piles.push({ kind: "tableau", cards: up(cards.slice(i, i + 1)) });
    return { piles, moves: 0 };
  },

  places() {
    const out: Place[] = [
      { column: 0, row: 0, fan: "none" },
      { column: 1, row: 0, fan: "none" },
      { column: 6, row: 0, fan: "none" },
    ];
    for (let r = 0; r < ROWS; r++) {
      for (let k = 0; k <= r; k++) out.push({ column: 3 - r / 2 + k, row: 1 + r * STEP, fan: "none", slot: false });
    }
    return out;
  },

  canPick(s, pile, index) {
    return index === s.piles[pile].cards.length - 1 && free(s, pile);
  },

  canDrop(s, m) {
    const cards = moving(s, m);
    const card = cards[0]?.card;
    if (!card || cards.length !== 1 || m.from === m.to || !free(s, m.from)) return false;
    if (m.to === DISCARD) return card.rank === 13;
    const t = top(s.piles[m.to]);
    return t !== undefined && free(s, m.to) && t.card.rank + card.rank === 13;
  },

  settle(s, move) {
    // A card dropped on its partner: take both away.
    if (!move || move.to === DISCARD) return s;
    const pair = s.piles[move.to].cards.slice(-2);
    if (pair.length !== 2 || pair[0].card.rank + pair[1].card.rank !== 13) return s;
    const piles = s.piles.map((p, i) => {
      if (i === move.to) return { ...p, cards: p.cards.slice(0, -2) };
      if (i === DISCARD) return { ...p, cards: [...p.cards, ...pair] };
      return p;
    });
    return { ...s, piles };
  },

  dealStock(s, variant): State | null {
    const stock = s.piles[STOCK].cards;
    const waste = s.piles[WASTE].cards;
    const piles = [...s.piles];
    const last = stock[stock.length - 1];
    if (last) {
      piles[STOCK] = { kind: "stock", cards: stock.slice(0, -1) };
      piles[WASTE] = { kind: "waste", cards: [...waste, { card: last.card, up: true }] };
    } else if (variant === "redeal" && waste.length > 0) {
      piles[STOCK] = { kind: "stock", cards: down([...waste].reverse().map((p) => p.card)) };
      piles[WASTE] = { kind: "waste", cards: [] };
    } else {
      return null;
    }
    return { piles, moves: s.moves + 1 };
  },

  autoplay: () => null,

  won: (s) => s.piles.every((p, i) => i < FIRST || p.cards.length === 0),
};
