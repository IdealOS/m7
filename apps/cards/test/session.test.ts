// Clicking cards and piles, undo and redo.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { Card } from "../src/cards.ts";
import { type Pile, type Placed, type Rules, type State, up } from "../src/game.ts";
import { freecell } from "../src/games/freecell.ts";
import { klondike } from "../src/games/klondike.ts";
import { bestTarget, find, reduce, type Session, start } from "../src/session.ts";

const card = (rank: number, suit: Card["suit"]): Card => ({ id: `${rank}${suit}`, rank, suit });
const pile = (kind: Pile["kind"], cards: Placed[] = []): Pile => ({ kind, cards });

/** A FreeCell session in `state`. */
function at(state: State, rules: Rules = freecell): Session {
  return { ...start(rules, 1), state };
}

const table: State = {
  moves: 0,
  piles: [
    pile("cell"), pile("cell"), pile("cell"), pile("cell"),
    pile("foundation"), pile("foundation"), pile("foundation"), pile("foundation"),
    pile("tableau", up([card(9, "S"), card(4, "H")])), pile("tableau", up([card(5, "C")])), pile("tableau", up([card(6, "D")])),
    pile("tableau", up([card(13, "C")])), pile("tableau", up([card(12, "C")])), pile("tableau", up([card(11, "C")])),
    pile("tableau", up([card(10, "C")])), pile("tableau", up([card(3, "C")])),
  ],
};

test("click a card to pick it up, then a pile to put it there", () => {
  let s = reduce(at(table), { type: "card", id: "4H" });
  assert.deepEqual(s.selected, { pile: 8, index: 1 });
  s = reduce(s, { type: "card", id: "5C" });
  assert.equal(s.selected, null);
  assert.deepEqual(find(s.state, "4H"), { pile: 9, index: 1 });
  assert.deepEqual(s.moved, ["4H"], "drawn on top while it moves");
  assert.equal(s.state.moves, 1);
});

test("a click that can't go there picks up the card clicked instead, or nothing", () => {
  let s = reduce(at(table), { type: "card", id: "4H" });
  s = reduce(s, { type: "card", id: "6D" });
  assert.deepEqual(s.selected, { pile: 10, index: 0 }, "4H doesn't go on 6D, so 6D is picked up");
  s = reduce(s, { type: "card", id: "9S" });
  assert.equal(s.selected, null, "9S is under 4H, not a run with it");
});

test("clicking the picked-up card again sends it where it best goes", () => {
  let s = reduce(at(table), { type: "card", id: "4H" });
  s = reduce(s, { type: "card", id: "4H" });
  assert.deepEqual(find(s.state, "4H"), { pile: 9, index: 1 }, "onto the 5 of clubs, not a free cell");
  assert.equal(bestTarget(freecell, table, { pile: 9, index: 0 }), 10, "5C goes on 6D");
});

test("an empty pile takes cards by clicking it", () => {
  let s = reduce(at(table), { type: "card", id: "4H" });
  s = reduce(s, { type: "pile", pile: 2 });
  assert.deepEqual(find(s.state, "4H"), { pile: 2, index: 0 });
});

test("undo and redo step through the states, and a new move forgets what was undone", () => {
  let s = reduce(reduce(at(table), { type: "card", id: "4H" }), { type: "card", id: "5C" });
  const after = s.state;
  s = reduce(s, { type: "undo" });
  assert.equal(s.state, table);
  assert.deepEqual(s.moved, ["4H"]);
  s = reduce(s, { type: "redo" });
  assert.equal(s.state, after);
  s = reduce(reduce(s, { type: "undo" }), { type: "card", id: "5C" });
  assert.equal(s.future.length, 1, "picking up isn't a move");
  s = reduce(s, { type: "card", id: "6D" });
  assert.equal(s.future.length, 0, "5C on 6D is");
  assert.equal(reduce(start(freecell, 1), { type: "undo" }).past.length, 0, "nothing to undo is fine");
});

test("the stock deals, and restart deals the same game again with undo kept", () => {
  let s = start(klondike, 11);
  const dealt = s.state;
  s = reduce(s, { type: "pile", pile: 0 });
  assert.equal(s.state.piles[1].cards.length >= 1 || s.state.piles.slice(2, 6).some((p) => p.cards.length > 0), true);
  s = reduce(s, { type: "card", id: s.state.piles[0].cards[0].card.id });
  assert.ok(s.state.moves >= 2, "clicking a stock card deals too");
  s = reduce(s, { type: "restart" });
  assert.deepEqual(s.state, dealt);
  assert.equal(reduce(s, { type: "undo" }).state.moves >= 2, true);
});

test("a new game of another kind starts with its first variant", () => {
  const s = reduce(start(klondike, 1, "draw3"), { type: "new", seed: 2, rules: freecell });
  assert.equal(s.rules, freecell);
  assert.equal(s.variant, "");
  assert.equal(reduce(start(klondike, 1, "draw3"), { type: "new", seed: 2 }).variant, "draw3", "the same kind keeps its variant");
});
