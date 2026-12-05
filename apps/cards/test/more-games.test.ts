// Yukon, Russian, Scorpion, Forty Thieves, Golf and Pyramid, and what every game
// in the menu must do.

import assert from "node:assert/strict";
import { test } from "node:test";

import { type Card, deck } from "../src/cards.ts";
import { apply, type Pile, type Placed, type State, up } from "../src/game.ts";
import { GAMES } from "../src/games.ts";
import { fortyThieves } from "../src/games/fortythieves.ts";
import { golf } from "../src/games/golf.ts";
import { at, free, pyramid } from "../src/games/pyramid.ts";
import { scorpion } from "../src/games/scorpion.ts";
import { russian, yukon } from "../src/games/yukon.ts";
import { layout } from "../src/layout.ts";
import { reduce, type Session, start } from "../src/session.ts";

const card = (rank: number, suit: Card["suit"], copy = ""): Card => ({ id: `${rank}${suit}${copy}`, rank, suit });
const pile = (kind: Pile["kind"], cards: Placed[] = []): Pile => ({ kind, cards });
const ids = (s: State) => s.piles.flatMap((p) => p.cards.map((c) => c.card.id)).sort();
const sizes = (s: State, kind: Pile["kind"]) => s.piles.filter((p) => p.kind === kind).map((p) => p.cards.length);
const variantsOf = (r: (typeof GAMES)[number]) => (r.variants.length ? r.variants.map((v) => v.name) : [""]);

test("every game deals each of its cards once, has a place for each pile, and fits the table", () => {
  const size = { width: 860, height: 576 };
  for (const rules of GAMES) {
    for (const variant of variantsOf(rules)) {
      const s = rules.deal(11, variant);
      const name = `${rules.name} ${variant}`;
      assert.equal(new Set(ids(s)).size, ids(s).length, `${name}: no card twice`);
      assert.ok(ids(s).length === 52 || ids(s).length === 104, `${name}: one deck or two`);
      assert.equal(rules.places(variant).length, s.piles.length, `${name}: a place per pile`);
      const t = layout(s, rules.places(variant), rules.columns, size, null, [], rules.rows);
      for (const c of t.cards) {
        assert.ok(c.x >= 0 && c.x + t.w <= size.width, `${name}: ${c.card.id} is across the table`);
        assert.ok(c.y >= 0 && c.y + t.h <= size.height, `${name}: ${c.card.id} is on the table, at ${c.y}`);
      }
      assert.ok(!rules.won(s), `${name}: not won as dealt`);
    }
  }
});

test("Yukon deals 1, then 6 to 11 cards a pile with 1 to 6 face down, and no stock", () => {
  const s = yukon.deal(3, "");
  assert.deepEqual(sizes(s, "tableau"), [1, 6, 7, 8, 9, 10, 11]);
  assert.deepEqual(s.piles.filter((p) => p.kind === "tableau").map((p) => p.cards.filter((c) => !c.up).length), [0, 1, 2, 3, 4, 5, 6]);
  assert.deepEqual(ids(s), deck().map((c) => c.id).sort());
  assert.equal(yukon.dealStock(s, ""), null);
});

test("Yukon moves any face-up card with what's on it; Russian only onto its own suit", () => {
  const s: State = {
    moves: 0,
    piles: [
      pile("foundation"), pile("foundation"), pile("foundation"), pile("foundation"),
      pile("tableau", [{ card: card(4, "C"), up: false }, ...up([card(9, "H"), card(2, "S"), card(12, "D")])]),
      pile("tableau", up([card(10, "S")])), pile("tableau", up([card(10, "H")])), pile("tableau"),
    ],
  };
  assert.ok(!yukon.canPick(s, 4, 0), "not a face-down card");
  assert.ok(yukon.canPick(s, 4, 1), "9H 2S QD isn't in order, but moves together");
  assert.ok(yukon.canDrop(s, { from: 4, index: 1, to: 5 }), "red 9 on black 10");
  assert.ok(!yukon.canDrop(s, { from: 4, index: 1, to: 6 }));
  assert.ok(!yukon.canDrop(s, { from: 4, index: 1, to: 7 }), "only a king on an empty pile");
  assert.ok(russian.canDrop(s, { from: 4, index: 1, to: 6 }), "Russian: 9H on 10H");
  assert.ok(!russian.canDrop(s, { from: 4, index: 1, to: 5 }), "not on 10S");
  const moved = yukon.settle(apply(s, { from: 4, index: 1, to: 5 }));
  assert.deepEqual(moved.piles[4].cards, [{ card: card(4, "C"), up: true }], "the card under turns up");
});

test("Russian puts up any card that fits a foundation by itself; Yukon waits for the other colour", () => {
  const s: State = {
    moves: 0,
    piles: [
      pile("foundation", up([card(1, "H"), card(2, "H")])), pile("foundation"), pile("foundation"), pile("foundation"),
      pile("tableau", up([card(3, "H")])),
    ],
  };
  assert.deepEqual(russian.autoplay(s), { from: 4, index: 0, to: 0 });
  assert.equal(yukon.autoplay(s), null);
});

test("Scorpion deals seven piles of seven, three down in the first four, and the stock onto the first three", () => {
  const s = scorpion.deal(8, "");
  assert.deepEqual(sizes(s, "tableau"), [7, 7, 7, 7, 7, 7, 7]);
  assert.deepEqual(s.piles.filter((p) => p.kind === "tableau").map((p) => p.cards.filter((c) => !c.up).length), [3, 3, 3, 3, 0, 0, 0]);
  const stock = s.piles[0].cards.map((c) => c.card.id);
  const dealt = scorpion.dealStock(s, "")!;
  assert.deepEqual(sizes(dealt, "tableau"), [8, 8, 8, 7, 7, 7, 7]);
  assert.deepEqual([5, 6, 7].map((i) => dealt.piles[i].cards.at(-1)!.card.id), [...stock].reverse());
  assert.ok(dealt.piles.slice(5, 8).every((p) => p.cards.at(-1)!.up));
  assert.equal(scorpion.dealStock(dealt, ""), null, "only once");
});

test("Scorpion builds down by suit with anything on top, kings fill empty piles, and full runs are put away", () => {
  const run = up(Array.from({ length: 12 }, (_, i) => card(12 - i, "S")));
  const s: State = {
    moves: 0,
    piles: [
      pile("stock"), pile("foundation"), pile("foundation"), pile("foundation"), pile("foundation"),
      pile("tableau", up([card(13, "S")])), pile("tableau", run), pile("tableau", up([card(6, "H"), card(9, "C")])),
      pile("tableau", up([card(7, "H")])), pile("tableau"),
    ],
  };
  assert.ok(scorpion.canDrop(s, { from: 7, index: 0, to: 8 }), "6H, with the 9C on it, onto 7H");
  assert.ok(!scorpion.canDrop(s, { from: 7, index: 0, to: 9 }), "not to an empty pile");
  assert.ok(scorpion.canDrop(s, { from: 5, index: 0, to: 9 }), "but a king may");
  const done = scorpion.settle(apply(s, { from: 6, index: 0, to: 5 }));
  assert.equal(done.piles[1].cards.length, 13, "K–A of spades put away");
  assert.equal(done.piles[5].cards.length, 0);
});

test("Forty Thieves deals ten piles of four up from two decks, and moves one card by suit", () => {
  const dealt = fortyThieves.deal(2, "");
  assert.deepEqual(sizes(dealt, "tableau"), Array(10).fill(4));
  assert.equal(dealt.piles[0].cards.length, 64);
  assert.equal(new Set(ids(dealt)).size, 104);
  const s: State = {
    moves: 0,
    piles: [
      pile("stock"), pile("waste", up([card(5, "D")])),
      ...Array.from({ length: 8 }, () => pile("foundation")),
      pile("tableau", up([card(6, "D")])), pile("tableau", up([card(6, "C"), card(4, "D")])), pile("tableau"),
    ],
  };
  assert.ok(fortyThieves.canDrop(s, { from: 1, index: 0, to: 10 }), "5D on 6D");
  assert.ok(!fortyThieves.canDrop(s, { from: 1, index: 0, to: 11 }), "not on another suit");
  assert.ok(!fortyThieves.canPick(s, 11, 0), "one card at a time");
  assert.ok(fortyThieves.canDrop(s, { from: 11, index: 1, to: 12 }), "any card on an empty pile");
  let last = dealt;
  for (let i = 0; i < 64; i++) last = fortyThieves.dealStock(last, "")!;
  assert.equal(last.piles[1].cards.length, 64);
  assert.equal(fortyThieves.dealStock(last, ""), null, "the stock goes through once");
});

test("Forty Thieves puts a card up by itself once both copies of the card below it are up", () => {
  const piles = (other: Placed[]): State => ({
    moves: 0,
    piles: [
      pile("stock"), pile("waste"),
      pile("foundation", up([card(1, "H"), card(2, "H")])), pile("foundation", other),
      ...Array.from({ length: 6 }, () => pile("foundation")),
      pile("tableau", up([card(3, "H")])),
    ],
  });
  assert.equal(fortyThieves.autoplay(piles(up([card(1, "H", "2")]))), null, "the other 2H could still need a place");
  assert.deepEqual(fortyThieves.autoplay(piles(up([card(1, "H", "2"), card(2, "H", "2")]))), { from: 10, index: 0, to: 2 });
});

test("Golf deals seven piles of five up and one card to the discard, and plays one higher or lower", () => {
  const dealt = golf.deal(6, "");
  assert.deepEqual(sizes(dealt, "tableau"), Array(7).fill(5));
  assert.equal(dealt.piles[0].cards.length, 16);
  assert.equal(dealt.piles[1].cards.length, 1);
  const s: State = {
    moves: 0,
    piles: [
      pile("stock", [{ card: card(9, "S"), up: false }]), pile("foundation", up([card(1, "C")])),
      pile("tableau", up([card(5, "H"), card(2, "D")])), pile("tableau", up([card(13, "S")])), pile("tableau", up([card(3, "S")])),
    ],
  };
  assert.ok(golf.canDrop(s, { from: 2, index: 1, to: 1 }), "2 on an ace");
  assert.ok(!golf.canDrop(s, { from: 3, index: 0, to: 1 }), "a king doesn't go on an ace");
  assert.ok(!golf.canDrop(s, { from: 4, index: 0, to: 1 }));
  assert.ok(!golf.canPick(s, 2, 0), "only the top card");
  const after = golf.dealStock(s, "")!;
  assert.equal(after.piles[1].cards.at(-1)!.card.id, "9S");
  assert.equal(golf.dealStock(after, ""), null);
});

test("Golf: clicking a card twice plays it to the discard, and clearing the piles wins", () => {
  const state: State = {
    moves: 0,
    piles: [pile("stock"), pile("foundation", up([card(7, "C")])), pile("tableau", up([card(8, "H")])), pile("tableau")],
  };
  let s: Session = { ...start(golf, 1), state };
  s = reduce(s, { type: "card", id: "8H" });
  s = reduce(s, { type: "card", id: "8H" });
  assert.equal(s.state.piles[1].cards.at(-1)!.card.id, "8H");
  assert.ok(golf.won(s.state));
});

/** A Pyramid state with `cards` placed at pyramid spots ([row, position, card])
 * and every other spot empty. */
function pyramidWith(cards: [number, number, Card][], waste: Card[] = [], stock: Card[] = []): State {
  const piles: Pile[] = [pile("stock", stock.map((c) => ({ card: c, up: false }))), pile("waste", up(waste)), pile("foundation")];
  for (let i = 0; i < 28; i++) piles.push(pile("tableau"));
  for (const [r, k, c] of cards) piles[at(r, k)] = pile("tableau", up([c]));
  return { piles, moves: 0 };
}

test("Pyramid deals 28 cards in seven rows and 24 to the stock; only the bottom row is free", () => {
  const s = pyramid.deal(4, "redeal");
  assert.equal(s.piles.slice(3).length, 28);
  assert.equal(s.piles[0].cards.length, 24);
  for (let r = 0; r < 7; r++) {
    for (let k = 0; k <= r; k++) assert.equal(free(s, at(r, k)), r === 6, `row ${r} spot ${k}`);
  }
});

test("Pyramid takes away a pair adding up to 13, then the card they covered is free", () => {
  const state = pyramidWith([[5, 0, card(10, "C")], [6, 0, card(6, "H")], [6, 1, card(7, "S")]]);
  assert.ok(!free(state, at(5, 0)), "covered");
  let s: Session = { ...start(pyramid, 1), state };
  s = reduce(s, { type: "card", id: "6H" });
  s = reduce(s, { type: "card", id: "7S" });
  assert.deepEqual(s.state.piles[2].cards.map((c) => c.card.id), ["7S", "6H"], "both taken away, the dropped card last");
  assert.ok(free(s.state, at(5, 0)));
  assert.ok(!pyramid.canDrop(state, { from: at(6, 0), index: 0, to: at(5, 0) }), "not onto a covered card");
  s = reduce(s, { type: "undo" });
  assert.deepEqual(s.state, state, "undo puts the pair back");
});

test("Pyramid takes a king by itself, pairs with the waste, and redeals only in that variant", () => {
  const state = pyramidWith([[6, 0, card(13, "D")], [6, 1, card(3, "D")]], [card(10, "C")]);
  assert.ok(pyramid.canDrop(state, { from: at(6, 0), index: 0, to: 2 }), "a king to the discard");
  assert.ok(!pyramid.canDrop(state, { from: at(6, 1), index: 0, to: 2 }), "nothing else alone");
  let s: Session = { ...start(pyramid, 1), state };
  s = reduce(s, { type: "card", id: "10C" });
  s = reduce(s, { type: "card", id: "3D" });
  assert.equal(s.state.piles[1].cards.length, 0, "10 from the waste with the 3");
  assert.equal(s.state.piles[at(6, 1)].cards.length, 0);
  assert.ok(!pyramid.won(s.state), "the king is left");
  s = reduce(s, { type: "card", id: "13D" });
  s = reduce(s, { type: "card", id: "13D" });
  assert.ok(pyramid.won(s.state), "clicking the king twice sends it away, and the pyramid is clear");
  const spent = pyramidWith([], [card(2, "C")]);
  assert.ok(pyramid.dealStock(spent, "redeal"));
  assert.equal(pyramid.dealStock(spent, "once"), null);
});
