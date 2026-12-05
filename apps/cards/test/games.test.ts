// The deals and the rules of each game.

import assert from "node:assert/strict";
import { test } from "node:test";

import { type Card, deck, shuffle } from "../src/cards.ts";
import { apply, type Pile, type Placed, type State, up } from "../src/game.ts";
import { freecell, mostThatMove } from "../src/games/freecell.ts";
import { klondike } from "../src/games/klondike.ts";
import { spider } from "../src/games/spider.ts";

const card = (rank: number, suit: Card["suit"], copy = ""): Card => ({ id: `${rank}${suit}${copy}`, rank, suit });
const pile = (kind: Pile["kind"], cards: Placed[] = []): Pile => ({ kind, cards });
const ids = (s: State) => s.piles.flatMap((p) => p.cards.map((c) => c.card.id)).sort();

test("a seed always shuffles the same way, and different seeds differently", () => {
  assert.deepEqual(shuffle(deck(), 42), shuffle(deck(), 42));
  assert.notDeepEqual(shuffle(deck(), 42), shuffle(deck(), 43));
  assert.equal(new Set(deck().map((c) => c.id)).size, 52);
});

test("Klondike deals 1 to 7 cards a pile, the top one up, and the rest to the stock", () => {
  const s = klondike.deal(7, "draw1");
  const tableau = s.piles.filter((p) => p.kind === "tableau");
  assert.deepEqual(tableau.map((p) => p.cards.length), [1, 2, 3, 4, 5, 6, 7]);
  assert.ok(tableau.every((p) => p.cards.every((c, i) => c.up === (i === p.cards.length - 1))));
  assert.equal(s.piles[0].cards.length, 24);
  assert.deepEqual(ids(s), deck().map((c) => c.id).sort(), "every card once");
});

test("Klondike builds down in alternating colours, kings on empty piles, suits up from aces", () => {
  const s: State = {
    moves: 0,
    piles: [
      pile("stock"), pile("waste", up([card(13, "S")])),
      pile("foundation", up([card(1, "H")])), pile("foundation"), pile("foundation"), pile("foundation"),
      pile("tableau", up([card(8, "C")])), pile("tableau", up([card(7, "D"), card(6, "S")])), pile("tableau"),
      pile("tableau", up([card(7, "S")])), pile("tableau", up([card(7, "H"), card(2, "H")])),
    ],
  };
  assert.ok(klondike.canPick(s, 7, 0));
  assert.ok(klondike.canDrop(s, { from: 7, index: 0, to: 6 }), "red 7 on black 8, with what's on it");
  assert.ok(!klondike.canPick(s, 10, 0), "7H, 2H isn't a run to pick up");
  assert.ok(!klondike.canDrop(s, { from: 9, index: 0, to: 6 }), "not black on black");
  assert.ok(klondike.canDrop(s, { from: 1, index: 0, to: 8 }), "a king on an empty pile");
  assert.ok(!klondike.canDrop(s, { from: 6, index: 0, to: 8 }), "nothing else");
  assert.ok(klondike.canDrop(s, { from: 10, index: 1, to: 2 }), "2H on AH");
  assert.ok(!klondike.canDrop(s, { from: 10, index: 1, to: 3 }), "not on an empty foundation");
  assert.ok(!klondike.canDrop(s, { from: 7, index: 0, to: 2 }), "and only one card at a time");
});

test("Klondike's stock deals one or three, then turns the waste over", () => {
  let s = klondike.deal(3, "draw3");
  const first = s.piles[0].cards.slice(-3).map((c) => c.card.id).reverse();
  s = klondike.dealStock(s, "draw3")!;
  assert.deepEqual(s.piles[1].cards.map((c) => c.card.id), first);
  assert.ok(s.piles[1].cards.every((c) => c.up));
  for (let i = 0; i < 7; i++) s = klondike.dealStock(s, "draw3")!;
  assert.equal(s.piles[0].cards.length, 0, "24 cards in eight deals of three");
  s = klondike.dealStock(s, "draw3")!;
  assert.equal(s.piles[0].cards.length, 24, "turned over");
  assert.ok(s.piles[0].cards.every((c) => !c.up));
  assert.deepEqual(s.piles[0].cards.slice(-3).map((c) => c.card.id).reverse(), first, "in the same order");
});

test("Klondike turns up a tableau card once it's uncovered", () => {
  const s = klondike.deal(9, "draw1");
  const moved = klondike.settle(apply(s, { from: 7, index: 1, to: 6 }));
  assert.ok(moved.piles[7].cards[0].up);
});

test("FreeCell deals all 52 up into piles of 7 and 6", () => {
  const s = freecell.deal(1, "");
  assert.deepEqual(s.piles.filter((p) => p.kind === "tableau").map((p) => p.cards.length), [7, 7, 7, 7, 6, 6, 6, 6]);
  assert.ok(s.piles.every((p) => p.cards.every((c) => c.up)));
  assert.deepEqual(ids(s), deck().map((c) => c.id).sort());
});

test("FreeCell moves as many cards at once as free cells and empty piles allow", () => {
  const run = up([card(9, "S"), card(8, "H"), card(7, "C"), card(6, "D")]);
  const piles = [
    pile("cell", up([card(1, "C")])), pile("cell"), pile("cell", up([card(2, "C")])), pile("cell", up([card(3, "C")])),
    pile("foundation"), pile("foundation"), pile("foundation"), pile("foundation"),
    pile("tableau", run), pile("tableau", up([card(10, "D")])), pile("tableau"), pile("tableau", up([card(5, "S")])),
    pile("tableau", up([card(5, "H")])), pile("tableau", up([card(5, "D")])), pile("tableau", up([card(4, "S")])), pile("tableau", up([card(4, "H")])),
  ];
  const s: State = { piles, moves: 0 };
  assert.equal(mostThatMove(s, 9), 4, "one free cell and one empty pile: (1 + 1) × 2");
  assert.equal(mostThatMove(s, 10), 2, "the empty pile is the target, so it doesn't count");
  assert.ok(freecell.canDrop(s, { from: 8, index: 0, to: 9 }), "all four onto the 10 of diamonds");
  assert.ok(!freecell.canDrop(s, { from: 8, index: 0, to: 10 }), "but only two to the empty pile");
  assert.ok(freecell.canDrop(s, { from: 8, index: 2, to: 10 }));
  assert.ok(freecell.canDrop(s, { from: 8, index: 3, to: 1 }), "one card to a free cell");
  assert.ok(!freecell.canDrop(s, { from: 8, index: 2, to: 1 }), "only one");
  assert.ok(!freecell.canDrop(s, { from: 8, index: 3, to: 0 }), "and only an empty one");
});

test("FreeCell and Klondike play safe cards to the foundations by themselves", () => {
  const s: State = {
    moves: 0,
    piles: [
      pile("cell", up([card(1, "S")])), pile("cell"), pile("cell"), pile("cell"),
      pile("foundation", up([card(1, "H"), card(2, "H")])), pile("foundation"), pile("foundation"), pile("foundation"),
      pile("tableau", up([card(3, "H")])),
    ],
  };
  assert.deepEqual(freecell.autoplay(s), { from: 0, index: 0, to: 5 }, "aces always go");
  const later: State = { ...s, piles: s.piles.map((p, i) => (i === 0 ? pile("cell") : p)) };
  assert.equal(freecell.autoplay(later), null, "3H waits until the black twos are up");
});

test("Spider deals 54 cards in ten piles, leaves 50 in the stock, and has 104 cards", () => {
  for (const variant of ["1", "2", "4"]) {
    const s = spider.deal(5, variant);
    assert.deepEqual(s.piles.filter((p) => p.kind === "tableau").map((p) => p.cards.length), [6, 6, 6, 6, 5, 5, 5, 5, 5, 5]);
    assert.equal(s.piles[0].cards.length, 50);
    assert.equal(new Set(ids(s)).size, 104, `${variant} suit(s): every id distinct`);
  }
  const suits = new Set(spider.deal(5, "2").piles.flatMap((p) => p.cards.map((c) => c.card.suit)));
  assert.deepEqual([...suits].sort(), ["H", "S"]);
});

test("Spider moves only one-suit runs, onto any card one higher", () => {
  const s: State = {
    moves: 0,
    piles: [
      pile("stock"), ...Array.from({ length: 8 }, () => pile("foundation")),
      pile("tableau", up([card(9, "S"), card(8, "S"), card(7, "H")])), pile("tableau", up([card(8, "H")])), pile("tableau"),
    ],
  };
  assert.ok(!spider.canPick(s, 9, 0), "9S 8S 7H mixes suits");
  assert.ok(spider.canPick(s, 9, 2));
  assert.ok(spider.canDrop(s, { from: 9, index: 2, to: 10 }), "7H on 8H");
  assert.ok(spider.canDrop(s, { from: 10, index: 0, to: 11 }), "anything on an empty pile");
});

test("Spider puts away a full run and won't deal while a pile is empty", () => {
  const run = up(Array.from({ length: 13 }, (_, i) => card(13 - i, "S")));
  const s: State = {
    moves: 0,
    piles: [
      pile("stock", up(Array.from({ length: 10 }, (_, i) => card(1, "H", `x${i}`)))),
      ...Array.from({ length: 8 }, () => pile("foundation")),
      pile("tableau", [{ card: card(5, "D"), up: false }, ...run]),
      ...Array.from({ length: 9 }, () => pile("tableau", up([card(2, "C")]))),
    ],
  };
  const settled = spider.settle(s);
  assert.equal(settled.piles[1].cards.length, 13, "to the first foundation");
  assert.deepEqual(settled.piles[9].cards, [{ card: card(5, "D"), up: true }], "and the card under turns up");
  assert.ok(spider.dealStock(s, "1"), "deals with every pile filled");
  const gap = { ...s, piles: s.piles.map((p, i) => (i === 18 ? pile("tableau") : p)) };
  assert.equal(spider.dealStock(gap, "1"), null);
});
