// Laying mines, opening cells, flags, chords, and how a game ends.

import assert from "node:assert/strict";
import { test } from "node:test";

import { type Board, chord, emptyBoard, flag, type Game, layField, look, makeGame, minesLeft, reveal, status } from "../src/board.ts";
import { classic, customSize, MODES, mostMines } from "../src/modes.ts";
import { hexagonal, square } from "../src/topology.ts";

const [beginner, , expert] = classic.sizes;

/** A 5 by 5 game with its mines where the picture has `*`. */
function drawn(picture: readonly string[]): { game: Game; board: Board } {
  const mines = [...picture.join("")].map((c) => (c === "*" ? 1 : 0));
  const count = mines.filter((m) => m > 0).length;
  const topology = square(picture[0].length, picture.length);
  const size = { id: "test", name: "Test", cols: topology.width, rows: topology.height, mines: count };
  const game: Game = { mode: classic, size, seed: 1, noGuess: false, date: null, start: null, topology };
  const numbers = mines.map((m, c) => (m > 0 ? 0 : classic.number(topology, mines, c)));
  return { game, board: { ...emptyBoard(game), field: { mines, numbers, sure: false } } };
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

test("the first cell opened is safe, and so are the ones round it", () => {
  for (const mode of MODES) {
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
  const flagged = reveal(game, flag(board, 3)!, 0)!;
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
  const flagged = flag(board, 0)!;
  assert.equal(minesLeft(game, flagged), 0);
  assert.equal(reveal(game, flagged, 0), null);
  assert.equal(minesLeft(game, flag(flagged, 0)!), 1);
  const open = reveal(game, board, 1)!;
  assert.equal(flag(open, 1), null);
  assert.equal(reveal(game, open, 1), null);
});

test("a chord opens the rest round a number whose mines are flagged", () => {
  const { game, board } = drawn(["*....", ".....", "..*..", ".....", "....."]);
  const one = reveal(game, board, 6)!; // a 2
  assert.equal(chord(game, one, 6), null, "not without its flags");
  const both = flag(flag(one, 0)!, 12)!;
  const after = chord(game, both, 6)!;
  assert.ok([1, 2, 5, 7, 10, 11].every((c) => after.open[c]));
  assert.equal(status(after), "won", "the blanks it opened opened the rest");
  assert.equal(chord(game, both, 7), null, "not on a closed cell");
});

test("a chord with a wrong flag opens a mine", () => {
  const { game, board } = drawn(["*....", ".....", "....*", ".....", "....."]);
  const wrong = flag(reveal(game, board, 6)!, 1)!;
  const after = chord(game, wrong, 6)!;
  assert.equal(status(after), "lost");
  assert.equal(after.exploded, 0);
  assert.equal(look(after, 0), "exploded");
  assert.equal(look(after, 1), "wrong");
  assert.equal(look(after, 14), "mine");
});

test("opening a mine loses, and nothing more can be done", () => {
  const { game, board } = drawn(["*....", "*....", ".....", ".....", "....."]);
  const after = reveal(game, flag(board, 5)!, 0)!;
  assert.equal(status(after), "lost");
  assert.equal(look(after, 5), "flag", "a right flag stays");
  assert.equal(reveal(game, after, 20), null);
  assert.equal(flag(after, 20), null);
});

test("opening every safe cell wins, and flags the mines", () => {
  const { game, board } = drawn(["*....", ".....", ".....", ".....", "....*"]);
  const after = reveal(game, board, 4)!;
  assert.equal(status(after), "won");
  assert.equal(look(after, 0), "flag");
  assert.equal(minesLeft(game, after), 0);
  assert.equal(status(emptyBoard(makeGame(classic, beginner, 1, false))), "ready");
});
