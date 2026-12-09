// A win's last cards go up to the foundations one at a time.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { Card } from "../src/cards.ts";
import { type Pile, type State, up } from "../src/game.ts";
import { freecell } from "../src/games/freecell.ts";
import { frames } from "../src/playback.ts";
import { movedBetween, reduce, start } from "../src/session.ts";

const card = (rank: number, suit: Card["suit"]): Card => ({ id: `${rank}${suit}`, rank, suit });
const upTo = (n: number, suit: Card["suit"]): Pile => ({ kind: "foundation", cards: up(Array.from({ length: n }, (_, i) => card(i + 1, suit))) });
const tableau = (...cards: Card[]): Pile => ({ kind: "tableau", cards: up(cards) });
const cell: Pile = { kind: "cell", cards: [] };

// Every suit is up to its ten, and the rest are stuck until the queen of spades
// moves off the jack of hearts.
const endgame: State = {
  moves: 40,
  piles: [
    cell, cell, cell, cell,
    upTo(10, "S"), upTo(10, "H"), upTo(10, "D"), upTo(10, "C"),
    tableau(card(13, "S"), card(11, "H"), card(12, "S")),
    tableau(card(13, "H"), card(12, "H"), card(11, "S")),
    tableau(card(13, "D"), card(12, "D"), card(11, "D")),
    tableau(card(13, "C"), card(12, "C"), card(11, "C")),
    tableau(), tableau(), tableau(), tableau(),
  ],
};

test("the move that wins keeps each state on the way, one card apart", () => {
  const s = reduce({ ...start(freecell, 1), state: endgame }, { type: "card", id: "12S" });
  const won = reduce(s, { type: "pile", pile: 0 });
  assert.ok(won.won);
  assert.ok(freecell.won(won.state));
  // The queen to the cell, then eleven of the twelve cards up (the last is `state`).
  assert.equal(won.between.length, 12);
  const shown = frames(endgame, won);
  assert.equal(shown.length, 13);
  assert.equal(shown.at(-1)?.state, won.state);
  let before = endgame;
  for (const f of shown) {
    assert.equal(movedBetween(before, f.state).length, 1, "one card moves at a time");
    before = f.state;
  }
  assert.equal(shown.at(-1)?.moved.length, 12, "every card that moved stays on top while it lands");
});

test("a move with no safe moves after it goes straight there", () => {
  const early: State = { moves: 0, piles: [cell, cell, cell, cell, ...endgame.piles.slice(4, 8).map((p) => ({ ...p, cards: [] })), tableau(card(5, "C")), tableau(card(6, "D"))] };
  const s = reduce({ ...start(freecell, 1), state: early }, { type: "card", id: "5C" });
  const moved = reduce(s, { type: "card", id: "6D" });
  assert.deepEqual(moved.between, []);
  assert.deepEqual(frames(early, moved), [{ state: moved.state, moved: ["5C"] }]);
});

test("undo goes straight back", () => {
  const s = reduce({ ...start(freecell, 1), state: endgame }, { type: "card", id: "12S" });
  const undone = reduce(reduce(s, { type: "pile", pile: 0 }), { type: "undo" });
  assert.deepEqual(undone.between, []);
});
