// Yukon: Klondike with every card dealt and no stock. Any face-up card moves,
// with whatever is on it, onto a card one higher of the other colour, so the
// cards that go with it needn't be in order. Kings start empty piles. Russian
// is the same game built down by suit, and harder.

import { deck, isRed, shuffle } from "../cards.ts";
import {
  down,
  fitsFoundation,
  foundationsFull,
  moving,
  type Pile,
  type Place,
  type Rules,
  safeBySuit,
  safeToFoundation,
  top,
  turnUp,
  up,
} from "../game.ts";

// Piles: 0-3 foundations, 4-10 tableau.

/** Yukon, or with `bySuit` Russian. */
function yukonRules(bySuit: boolean): Rules {
  return {
    id: bySuit ? "russian" : "yukon",
    name: bySuit ? "Russian" : "Yukon",
    summary: bySuit
      ? "Yukon built by suit: move any face-up card, with the cards on it, onto the card a rank higher of its own suit. Harder."
      : "Like Klondike with no stock: move any face-up card, with everything on it, onto a card a rank higher of the other colour.",
    howTo: [
      "Move all 52 cards to the four foundations at the top right, each built up in one suit from the ace to the king.",
      bySuit
        ? "Every card is dealt into seven piles, some face down. Put any face-up card on the card a rank higher of its own suit: the 6 of hearts on the 7 of hearts. The cards on top of it go with it, in order or not."
        : "Every card is dealt into seven piles, some face down. Put any face-up card on a card a rank higher of the other colour: a red 6 on a black 7. The cards on top of it go with it, in order or not.",
      "Only a king goes in an empty pile. A face-down card turns over when it's uncovered. There's no stock: every card is on the table from the start. Cards that can't be needed any more go up to the foundations by themselves." +
        (bySuit ? " Russian is Yukon built by suit, and harder." : ""),
    ],
    columns: 7,
    variants: [],

    deal(seed) {
      const cards = shuffle(deck(), seed);
      const piles: Pile[] = Array.from({ length: 4 }, (): Pile => ({ kind: "foundation", cards: [] }));
      // The first pile has one card; the others i face down under five face up.
      piles.push({ kind: "tableau", cards: up(cards.slice(0, 1)) });
      let at = 1;
      for (let i = 1; i < 7; i++) {
        const pile = cards.slice(at, at + i + 5);
        at += i + 5;
        piles.push({ kind: "tableau", cards: [...down(pile.slice(0, i)), ...up(pile.slice(i))] });
      }
      return { piles, moves: 0 };
    },

    places() {
      const out: Place[] = [];
      for (let i = 0; i < 4; i++) out.push({ column: 3 + i, row: 0, fan: "none" });
      for (let i = 0; i < 7; i++) out.push({ column: i, row: 1, fan: "down" });
      return out;
    },

    canPick(s, pile, index) {
      const p = s.piles[pile];
      if (p.kind === "foundation") return index === p.cards.length - 1 && index >= 0;
      return p.kind === "tableau" && p.cards[index]?.up === true;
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
      if (!t.up || t.card.rank !== first.rank + 1) return false;
      return bySuit ? t.card.suit === first.suit : isRed(t.card.suit) !== isRed(first.suit);
    },

    settle: turnUp,

    dealStock: () => null,

    // By suit, a card fitting a foundation can hold nothing still in play.
    autoplay: (s) => (bySuit ? safeBySuit(s, ["tableau"], 1) : safeToFoundation(s, ["tableau"])),

    won: foundationsFull,
  };
}

export const yukon = yukonRules(false);
export const russian = yukonRules(true);
