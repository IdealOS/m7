// Working out boards by logic, and dealing ones that need no guess.

import assert from "node:assert/strict";
import { test } from "node:test";

import { layField, makeGame } from "../src/board.ts";
import { classic, customSize, hexagons, type Mode, wrapped } from "../src/modes.ts";
import { findHint, solvable } from "../src/solver.ts";
import { square } from "../src/topology.ts";

/** A board from a picture: `*` a mine, `o` an open cell, `.` a closed safe one. */
function drawn(...picture: string[]) {
  const cells = [...picture.join("")];
  const topology = square(picture[0].length, picture.length);
  const mines = cells.map((c) => (c === "*" ? 1 : 0));
  const numbers = mines.map((_, c) => classic.number(topology, mines, c));
  const count = mines.filter((m) => m > 0).length;
  const none = cells.map(() => 0);
  return { topology, mines, numbers, count, open: cells.map((c) => c === "o"), none };
}
const hint = (b: ReturnType<typeof drawn>, flags = b.none) => findHint(b.topology, b.numbers, b.count, b.open, flags);

test("rule 1: a number with as many closed cells as mines has them all", () => {
  const b = drawn("*oo", "ooo", "ooo");
  assert.deepEqual(hint(b), { cell: 0, mine: true });
  assert.equal(hint(b, [1, ...b.none.slice(1)]), null, "nothing left to tell once it's flagged");
});

test("rule 2: two numbers that share cells tell of the ones they don't", () => {
  // Along the edge, 1 1 ...: the first sees two closed cells and the second those
  // and one more, which must be safe. No number tells it alone.
  const b = drawn(".*.*.*", "*.*.*.", "*..*.*", "oooooo");
  assert.deepEqual(b.numbers.slice(18, 20), [1, 1]);
  assert.deepEqual(hint(b), { cell: 14, mine: false });
});

test("a hint is never wrong, and there's none where it takes a guess", () => {
  // Two cells in a corner, one a mine, behind a wall of mines.
  const b = drawn(".*oo", "**oo", "oooo");
  const h = hint(b);
  assert.ok(h === null || b.mines[h.cell] === (h.mine ? 1 : 0));
  const guess = drawn("*.", "oo");
  assert.equal(hint(guess), null);
  assert.equal(solvable(guess.topology, guess.numbers, 1, 2), false);
});

test("the count of mines settles the end", () => {
  // Every mine is found, so the cell shut in the corner is safe.
  const b = drawn(".*o", "**o", "ooo");
  assert.deepEqual(hint(b), { cell: 0, mine: false });
});

function allSolved(mode: Mode) {
  for (const size of mode.sizes) {
    for (let seed = 1; seed <= 1000; seed++) {
      const game = makeGame(mode, size, seed, true);
      const first = (seed * 37) % game.topology.count;
      const { mines, numbers, sure } = layField(game, first);
      assert.ok(sure, `${size.id} ${seed}`);
      assert.equal(mines.reduce((a, b) => a + b, 0), size.mines);
      assert.equal(numbers[first], 0, "and the start is still clear");
      assert.ok(solvable(game.topology, numbers, size.mines, first), `${size.id} ${seed} is solved from the start`);
    }
  }
}

test("1,000 seeded Expert deals, and the other sizes', are all solved by logic", () => allSolved(classic));

test("and so are as many of the hexagonal board's", () => allSolved(hexagons));

test("and of the ones that wrap round", () => allSolved(wrapped));

test("a seed and first cell always deal the same board", () => {
  const field = () => layField(makeGame(classic, classic.sizes[2], 77, true), 200);
  assert.deepEqual(field(), field());
});

test("a board too full of mines is still dealt, and says it isn't sure", () => {
  const size = customSize(40, 24, 500);
  const f = layField(makeGame(classic, size, 1, true), 300);
  assert.equal(f.sure, false);
  assert.equal(f.mines.reduce((a, b) => a + b, 0), 500);
  assert.equal(f.mines[300], 0);
});
