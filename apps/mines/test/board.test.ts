// Laying mines, opening cells, flags, chords, and how a game ends.

import assert from "node:assert/strict";
import { test } from "node:test";

import { amount, type Board, chord, emptyBoard, flag, type Game, layField, look, makeGame, minesLeft, mostIn, reveal, status } from "../src/board.ts";
import { classic, customSize, MODES, mostMines, type Piles, piled } from "../src/modes.ts";
import { cellUnder, follow, framed, tiles } from "../src/table.ts";
import { hexagonal, square, torus } from "../src/topology.ts";

const [beginner, , expert] = classic.sizes;

/** A 5 by 5 game with its mines where the picture has `*`. */
function drawn(picture: readonly string[]): { game: Game; board: Board } {
  const mines = [...picture.join("")].map((c) => (c === "*" ? 1 : 0));
  const count = mines.filter((m) => m > 0).length;
  const topology = square(picture[0].length, picture.length);
  const size = { id: "test", name: "Test", cols: topology.width, rows: topology.height, mines: count };
  const game: Game = { mode: classic, size, seed: 1, noGuess: false, date: null, start: null, piles: null, topology };
  const numbers = mines.map((m, c) => (m > 0 ? 0 : classic.number(topology, mines, c)));
  return { game, board: { ...emptyBoard(game), field: { mines, numbers, tea: [], liars: [], sure: false } } };
}
const shown = (b: Board) => b.open.map((o) => (o ? "o" : ".")).join("").match(/.{5}/g);

test("a square's neighbors, and the cell at a place", () => {
  const t = square(4, 3);
  assert.deepEqual(t.neighbors(0), [1, 4, 5]);
  assert.deepEqual(t.neighbors(5), [0, 1, 2, 4, 6, 8, 9, 10]);
  assert.deepEqual(t.neighbors(11), [6, 7, 10]);
  for (let c = 0; c < t.count; c++) {
    const { x, y } = t.at(c);
    assert.equal(t.cellAt(x + 0.5, y + 0.5), c);
  }
  assert.equal(t.cellAt(-0.1, 1), null);
  assert.equal(t.cellAt(4, 1), null);
  assert.equal(t.step(0, "left"), 0);
  assert.equal(t.step(0, "down"), 4);
});

test("a hexagon's neighbors touch it, all round", () => {
  const t = hexagonal(6, 5);
  assert.deepEqual(t.neighbors(0), [1, 6]);
  assert.deepEqual(t.neighbors(8), [2, 3, 7, 9, 14, 15], "in a row to the right");
  assert.deepEqual(t.neighbors(14), [7, 8, 13, 15, 19, 20], "in a row to the left");
  // The neighbors are just the cells whose middles are 1 away.
  for (let a = 0; a < t.count; a++) {
    const near = Array.from({ length: t.count }, (_, b) => b).filter((b) => b !== a && Math.hypot(t.at(a).x - t.at(b).x, t.at(a).y - t.at(b).y) < 1.01);
    assert.deepEqual([...t.neighbors(a)].sort((p, q) => p - q), near);
  }
});

test("a click just inside a hexagon's corners and edges is on it, and just outside isn't", () => {
  const t = hexagonal(6, 5);
  const corners = t.shape.corners!;
  const [cx, cy] = [t.shape.w / 2, t.shape.h / 2];
  for (let c = 0; c < t.count; c++) {
    const at = t.at(c);
    corners.forEach((p, i) => {
      const q = corners[(i + 1) % corners.length];
      for (const edge of [p, { x: (p.x + q.x) / 2, y: (p.y + q.y) / 2 }]) {
        const place = (k: number) => t.cellAt(at.x + cx + (edge.x - cx) * k, at.y + cy + (edge.y - cy) * k);
        assert.equal(place(0.98), c);
        const next = place(1.02);
        assert.ok(next === null || t.neighbors(c).includes(next));
      }
    });
  }
  assert.equal(t.cellAt(0.02, 0.02), null, "the notch at the corner of the board");
  assert.equal(t.cellAt(-5, -5), null);
  assert.equal(t.cellAt(t.width + 3, t.height + 3), null);
});

test("on hexagons, the arrows go along the row and zigzag up and down, to touching cells", () => {
  const t = hexagonal(6, 5);
  assert.equal(t.step(8, "left"), 7);
  assert.equal(t.step(8, "down"), 14);
  assert.equal(t.step(14, "down"), 20);
  assert.equal(t.step(2, "up"), 2);
  assert.equal(t.step(5, "right"), 5);
  for (let c = 0; c < t.count; c++) {
    for (const dir of ["left", "right", "up", "down"] as const) {
      const to = t.step(c, dir);
      assert.ok(to === c || t.neighbors(c).includes(to));
    }
  }
});

test("a board that wraps gives every cell eight neighbors, across the edges", () => {
  const t = torus(6, 5);
  assert.deepEqual([...t.neighbors(0)].sort((a, b) => a - b), [1, 5, 6, 7, 11, 24, 25, 29]);
  for (let c = 0; c < t.count; c++) {
    assert.equal(new Set(t.neighbors(c)).size, 8);
    for (const n of t.neighbors(c)) assert.ok(t.neighbors(n).includes(c));
  }
  assert.equal(t.step(0, "left"), 5);
  assert.equal(t.step(0, "up"), 24);
  assert.equal(t.step(29, "right"), 24);
  assert.equal(t.step(29, "down"), 5);
});

test("opening and chording go across the edges of a board that wraps", () => {
  const { game: flat, board } = drawn(["....*", "....*", ".....", ".....", "....."]);
  const topology = torus(5, 5);
  const { mines } = board.field!;
  const game: Game = { ...flat, topology };
  const b: Board = { ...board, field: { mines, numbers: mines.map((m, c) => (m > 0 ? 0 : classic.number(topology, mines, c))), tea: [], liars: [], sure: false } };
  // The column on the far side counts the mines too, and row 4 is next to row 0.
  assert.equal(b.field!.numbers[0], 2);
  assert.equal(b.field!.numbers[24], 1);
  assert.deepEqual(shown(reveal(game, b, 12)!), ["oooo.", "oooo.", "ooooo", "ooooo", "ooooo"]);
  const flagged = flag(game, flag(game, reveal(game, b, 0)!, 4)!, 9)!;
  const after = chord(game, flagged, 0)!;
  assert.ok(after.open[24] && after.open[20] && after.exploded === null);
});

test("a board that wraps can be moved round, with the far side in the strip", () => {
  const t = torus(6, 5);
  for (const pan of [{ x: 0, y: 0 }, { x: 4, y: 3 }]) {
    const { inside, strip } = tiles(t, pan);
    assert.equal(inside.length, 30);
    assert.equal(strip.length, 8 * 7 - 30, "the strip goes all round");
    const all = [...inside, ...strip];
    assert.equal(new Set(all.map(({ x, y }) => `${x},${y}`)).size, 56, "with one tile at each place");
    assert.equal(new Set(all.map(({ key }) => key)).size, 56);
    for (const { cell, x, y } of all) {
      assert.equal(cellUnder(t, pan, x + 0.5, y + 0.5), cell);
      // What's drawn to its right is what the board says is there.
      const right = all.find((o) => o.x === x + 1 && o.y === y);
      if (right) assert.equal(right.cell, t.step(cell, "right"));
    }
    assert.equal(cellUnder(t, pan, -1.1, 0), null);
  }
  const flat = tiles(square(6, 5), { x: 0, y: 0 });
  assert.equal(flat.strip.length, 0);
});

test("a board that wraps moves along with the cursor at its edge", () => {
  const t = torus(6, 5);
  const still = { x: 0, y: 0 };
  assert.deepEqual(follow(t, still, 0, "right"), still);
  const pan = follow(t, still, 0, "left");
  assert.deepEqual(pan, { x: 5, y: 0 });
  assert.deepEqual(framed(t, pan, t.step(0, "left")), { x: 0, y: 0 }, "the cursor stays at the edge");
  assert.deepEqual(follow(t, still, 29, "down"), { x: 0, y: 1 });
  assert.deepEqual(follow(square(6, 5), still, 0, "left"), still);
});

test("the first cell opened is safe, and so are the ones round it", () => {
  // Night Garden's cells hold levels, not counts: garden.test.ts looks at its deals.
  for (const mode of MODES.filter((m) => !m.sizes[0].night)) {
    for (const size of mode.sizes) {
      for (let seed = 1; seed <= 60; seed++) {
        const game = makeGame(mode, size, seed, false);
        const first = (seed * 37) % game.topology.count;
        const { mines, numbers } = layField(game, first);
        assert.equal(mines.reduce((a, b) => a + b, 0), size.mines);
        assert.equal(numbers[first], 0);
        assert.ok([first, ...game.topology.neighbors(first)].every((c) => mines[c] === 0));
      }
    }
  }
});

test("a seed always deals the same board, and moves only the mines near the start", () => {
  const game = makeGame(classic, expert, 77, false);
  assert.deepEqual(layField(game, 200), layField(makeGame(classic, expert, 77, false), 200));
  const [a, b] = [layField(game, 0), layField(game, 479)];
  const differ = a.mines.filter((m, c) => m !== b.mines[c]).length;
  assert.ok(differ <= 16, `${differ} cells differ`);
  assert.notDeepEqual(a.mines, layField(makeGame(classic, expert, 78, false), 0).mines);
});

test("the fullest custom board still has a safe start", () => {
  const size = customSize(5, 5, 999);
  assert.equal(size.mines, mostMines(5, 5));
  const game = makeGame(classic, size, 3, false);
  for (let first = 0; first < 25; first++) {
    const f = layField(game, first);
    assert.equal(f.mines[first], 0);
    assert.equal(f.mines.reduce((a, b) => a + b, 0), size.mines);
  }
});

test("opening a blank cell opens the blanks it's joined to and the numbers round them, but not flags", () => {
  const { game, board } = drawn([".....", ".....", "*****", ".....", "....."]);
  const after = reveal(game, board, 0)!;
  assert.deepEqual(shown(after), ["ooooo", "ooooo", ".....", ".....", "....."]);
  assert.equal(after.left, 10);
  assert.equal(status(after), "playing");
  const flagged = reveal(game, flag(game, board, 3)!, 0)!;
  assert.equal(shown(flagged)![0], "ooo..", "the flag, and what only it led to, stay closed");
});

test("numbers count the mines round a cell", () => {
  const { game, board } = drawn(["*.*..", "...*.", "*.*..", ".....", "....*"]);
  const b = reveal(game, board, 6)!;
  assert.equal(b.field!.numbers[6], 4);
  assert.equal(b.field!.numbers[7], 3);
  assert.equal(look(b, 6), "number");
  assert.equal(look(b, 0), "closed");
});

test("a flagged cell can't be opened, and an open one can't be flagged", () => {
  const { game, board } = drawn(["*....", ".....", ".....", ".....", "....."]);
  const flagged = flag(game, board, 0)!;
  assert.equal(minesLeft(game, flagged), 0);
  assert.equal(reveal(game, flagged, 0), null);
  assert.equal(minesLeft(game, flag(game, flagged, 0)!), 1);
  const open = reveal(game, board, 1)!;
  assert.equal(flag(game, open, 1), null);
  assert.equal(reveal(game, open, 1), null);
});

test("a chord opens the rest round a number whose mines are flagged", () => {
  const { game, board } = drawn(["*....", ".....", "..*..", ".....", "....."]);
  const one = reveal(game, board, 6)!; // a 2
  assert.equal(chord(game, one, 6), null, "not without its flags");
  const both = flag(game, flag(game, one, 0)!, 12)!;
  const after = chord(game, both, 6)!;
  assert.ok([1, 2, 5, 7, 10, 11].every((c) => after.open[c]));
  assert.equal(status(after), "won", "the blanks it opened opened the rest");
  assert.equal(chord(game, both, 7), null, "not on a closed cell");
});

test("a chord with a wrong flag opens a mine", () => {
  const { game, board } = drawn(["*....", ".....", "....*", ".....", "....."]);
  const wrong = flag(game, reveal(game, board, 6)!, 1)!;
  const after = chord(game, wrong, 6)!;
  assert.equal(status(after), "lost");
  assert.equal(after.exploded, 0);
  assert.equal(look(after, 0), "exploded");
  assert.equal(look(after, 1), "wrong");
  assert.equal(look(after, 14), "mine");
});

test("opening a mine loses, and nothing more can be done", () => {
  const { game, board } = drawn(["*....", "*....", ".....", ".....", "....."]);
  const after = reveal(game, flag(game, board, 5)!, 0)!;
  assert.equal(status(after), "lost");
  assert.equal(look(after, 5), "flag", "a right flag stays");
  assert.equal(reveal(game, after, 20), null);
  assert.equal(flag(game, after, 20), null);
});

test("opening every safe cell wins, and flags the mines", () => {
  const { game, board } = drawn(["*....", ".....", ".....", ".....", "....*"]);
  const after = reveal(game, board, 4)!;
  assert.equal(status(after), "won");
  assert.equal(look(after, 0), "flag");
  assert.equal(minesLeft(game, after), 0);
  assert.equal(status(emptyBoard(makeGame(classic, beginner, 1, false))), "ready");
});

/** The drawn game with some of its mines piled up: a digit is a cell of that many. */
function drawnPiles(picture: readonly string[]): { game: Game; board: Board } {
  const { game: flat, board } = drawn(picture);
  const mines = [...picture.join("")].map((c) => Number(c) || 0);
  const game: Game = { ...flat, mode: piled, piles: { most: 3, often: "some" }, size: { ...flat.size, mines: mines.reduce((a, b) => a + b, 0) } };
  const numbers = mines.map((m, c) => (m > 0 ? 0 : piled.number(game.topology, mines, c)));
  return { game, board: { ...board, field: { mines, numbers, tea: [], liars: [], sure: false }, left: mines.filter((m) => m === 0).length } };
}

test("with piled mines, numbers and the mines left count every mine", () => {
  const { game, board } = drawnPiles(["2.1..", ".....", "...3.", ".....", "....."]);
  assert.deepEqual(board.field!.numbers.slice(0, 5), [0, 3, 0, 1, 0]);
  assert.equal(board.field!.numbers[7], 4);
  assert.equal(minesLeft(game, board), 6);
  assert.equal(minesLeft(game, flag(game, flag(game, board, 0)!, 0)!), 4);
});

test("flagging a cell again counts its flags up to the most, then clears it", () => {
  const { game, board } = drawnPiles(["2.1..", ".....", "...3.", ".....", "....."]);
  let b = board;
  const seen = [1, 2, 3, 0, 1].map(() => (b = flag(game, b, 0)!).flags[0]);
  assert.deepEqual(seen, [1, 2, 3, 0, 1]);
  const two: Game = { ...game, piles: { most: 2, often: "some" } };
  assert.equal(flag(two, flag(two, flag(two, board, 0)!, 0)!, 0)!.flags[0], 0);
});

test("a chord on piled mines wants as many flags as mines", () => {
  const { game, board } = drawnPiles(["2.1..", ".....", "...3.", ".....", "....."]);
  const once = flag(game, flag(game, reveal(game, board, 1)!, 0)!, 2)!;
  assert.equal(chord(game, once, 1), null, "two flags for three mines");
  const after = chord(game, flag(game, once, 0)!, 1)!;
  assert.equal(after.exploded, null);
  assert.ok(after.open[5] && after.open[6] && after.open[7]);
});

test("a lost board of piled mines shows how many were where the flags were wrong", () => {
  const { game, board } = drawnPiles(["2.1..", ".....", "...3.", ".....", "....."]);
  const b = reveal(game, flag(game, flag(game, board, 0)!, 24)!, 13)!;
  assert.equal(status(b), "lost");
  assert.deepEqual([look(b, 0), amount(b, 0)], ["mine", 2]);
  assert.deepEqual([look(b, 13), amount(b, 13)], ["exploded", 3]);
  assert.equal(look(b, 24), "wrong");
});

test("piled mines are dealt to the count, no more than may be in a cell, and the board can be won", () => {
  for (const most of [2, 3] as const) {
    for (const often of ["few", "some", "many"] as const) {
      const piles: Piles = { most, often };
      let highest = 0;
      for (let seed = 1; seed <= 50; seed++) {
        const game = makeGame(piled, piled.sizes[1], seed, seed % 2 === 0, piles);
        let b = reveal(game, emptyBoard(game), 100)!;
        const { mines } = b.field!;
        highest = Math.max(highest, ...mines);
        assert.equal(mines.reduce((x, y) => x + y, 0), game.size.mines);
        mines.forEach((m, c) => m === 0 && (b = reveal(game, b, c) ?? b));
        assert.equal(status(b), "won");
        assert.equal(minesLeft(game, b), 0);
        const at = mines.indexOf(Math.max(...mines));
        assert.deepEqual([look(b, at), amount(b, at)], ["flag", mines[at]]);
      }
      assert.equal(highest, most);
      assert.equal(mostIn(makeGame(piled, piled.sizes[1], 1, true, piles)), most);
    }
  }
  assert.equal(mostIn(makeGame(classic, expert, 1, true, { most: 3, often: "some" })), 1);
});
