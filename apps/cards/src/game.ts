// What every game shares: piles of cards, moves between them, and the rules a
// game supplies. A state is never changed in place; a move gives a new one, so
// undo is keeping the old states.

import type { Card, Suit } from "./cards.ts";
import { isRed } from "./cards.ts";

export type PileKind = "stock" | "waste" | "foundation" | "tableau" | "cell";

export interface Placed {
  readonly card: Card;
  readonly up: boolean;
}

export interface Pile {
  readonly kind: PileKind;
  readonly cards: readonly Placed[];
}

export interface State {
  readonly piles: readonly Pile[];
  /** Moves made, stock deals included. */
  readonly moves: number;
}

/** Take the cards of pile `from` from `index` up, and put them on pile `to`. */
export interface Move {
  readonly from: number;
  readonly index: number;
  readonly to: number;
}

/** How a pile's cards spread: stacked, fanned down (tableaus), or the top few
 * fanned right (a draw-three waste). */
export type Fan = "none" | "down" | "right";

/** Where a pile sits: a column of the table's grid, in the top row or the
 * tableau row below it. */
export interface Place {
  readonly column: number;
  readonly row: 0 | 1;
  readonly fan: Fan;
  /** Cards fanned right, for `fan: "right"`. */
  readonly spread?: number;
}

/** A game's choices, such as how many cards Klondike draws. */
export interface Variant {
  readonly name: string;
  readonly label: string;
}

export interface Rules {
  readonly id: string;
  readonly name: string;
  /** Columns in the table's grid. */
  readonly columns: number;
  readonly variants: readonly Variant[];
  /** A new game, number `seed`, of the variant named `variant`. */
  deal(seed: number, variant: string): State;
  /** Where each pile sits, for this variant. */
  places(variant: string): readonly Place[];
  /** Whether the cards of `pile` from `index` up may be picked up. */
  canPick(s: State, pile: number, index: number): boolean;
  /** Whether those cards may go on pile `to`. */
  canDrop(s: State, move: Move): boolean;
  /** Tidy up after a move: turn up uncovered cards, put away finished runs. */
  settle(s: State): State;
  /** Click the stock: deal, or turn the waste over; null if it can't now. */
  dealStock(s: State, variant: string): State | null;
  /** The next move that's always safe to make for the player (to a foundation),
   * if any. */
  autoplay(s: State): Move | null;
  won(s: State): boolean;
}

// --- Helpers the games share ---------------------------------------------------------

export function top(p: Pile): Placed | undefined {
  return p.cards[p.cards.length - 1];
}

export function up(cards: readonly Card[]): Placed[] {
  return cards.map((card) => ({ card, up: true }));
}

export function down(cards: readonly Card[]): Placed[] {
  return cards.map((card) => ({ card, up: false }));
}

/** `cards` descend by one, alternating red and black. */
export function alternating(cards: readonly Placed[]): boolean {
  return cards.every(
    (p, i) => p.up && (i === 0 || (p.card.rank === cards[i - 1].card.rank - 1 && isRed(p.card.suit) !== isRed(cards[i - 1].card.suit))),
  );
}

/** `cards` descend by one in one suit. */
export function sameSuit(cards: readonly Placed[]): boolean {
  return cards.every(
    (p, i) => p.up && (i === 0 || (p.card.rank === cards[i - 1].card.rank - 1 && p.card.suit === cards[i - 1].card.suit)),
  );
}

/** Whether one card, `card`, may go on foundation pile `p` (built up by suit from the ace). */
export function fitsFoundation(card: Card, p: Pile): boolean {
  const t = top(p);
  return t ? t.card.suit === card.suit && t.card.rank === card.rank - 1 : card.rank === 1;
}

/** The cards a move takes. */
export function moving(s: State, m: Move): readonly Placed[] {
  return s.piles[m.from].cards.slice(m.index);
}

/** `s` with move `m` made (unchecked), before the rules settle it. */
export function apply(s: State, m: Move): State {
  const cards = moving(s, m);
  const piles = s.piles.map((p, i) => {
    if (i === m.from) return { ...p, cards: p.cards.slice(0, m.index) };
    if (i === m.to) return { ...p, cards: [...p.cards, ...cards] };
    return p;
  });
  return { ...s, piles, moves: s.moves + 1 };
}

/** Turn up the top card of each tableau pile that's face down. */
export function turnUp(s: State): State {
  let changed = false;
  const piles = s.piles.map((p) => {
    const t = top(p);
    if (p.kind !== "tableau" || !t || t.up) return p;
    changed = true;
    return { ...p, cards: [...p.cards.slice(0, -1), { card: t.card, up: true }] };
  });
  return changed ? { ...s, piles } : s;
}

/** The piles of `kind`, by index. */
export function indexes(s: State, kind: PileKind): number[] {
  return s.piles.flatMap((p, i) => (p.kind === kind ? [i] : []));
}

/** The next safe move to a foundation, for games built by suit in alternating
 * colours (Klondike, FreeCell): a card goes up once both cards of the other
 * colour it could hold are up, so it's never needed in the tableau again. */
export function safeToFoundation(s: State, from: readonly PileKind[]): Move | null {
  const foundations = indexes(s, "foundation");
  const height = (suit: Suit) => {
    const f = foundations.find((i) => top(s.piles[i])?.card.suit === suit);
    return f === undefined ? 0 : s.piles[f].cards.length;
  };
  for (const [i, p] of s.piles.entries()) {
    if (!from.includes(p.kind)) continue;
    const t = top(p);
    if (!t || !t.up) continue;
    const { rank, suit } = t.card;
    const others = (isRed(suit) ? ["S", "C"] : ["H", "D"]) as Suit[];
    if (rank > 2 && !others.every((o) => height(o) >= rank - 1)) continue;
    const to = foundations.find((f) => fitsFoundation(t.card, s.piles[f]));
    if (to !== undefined) return { from: i, index: p.cards.length - 1, to };
  }
  return null;
}
