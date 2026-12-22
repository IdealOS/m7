// Night Garden: what's dealt, what meeting a creature does, tea, marks, saving,
// and how often the bots win.

import assert from "node:assert/strict";
import { test } from "node:test";

import { type Board, chord, emptyBoard, type Field, flag, type Game, look, makeGame, mark, minesLeft, reveal, status } from "../src/board.ts";
import { drink, FLASKS, fright, START, stillOut, type You } from "../src/garden.ts";
import { classic, garden, MODES, type Size } from "../src/modes.ts";
import { restore, saved } from "../src/save.ts";
import { reduce, start } from "../src/session.ts";
import { findFree } from "../src/solver.ts";
import { CAREFUL, CARELESS, play, type Player, SIMPLE } from "./bot.ts";

const [easy, normal, hard] = garden.sizes;

/** A garden with the creatures drawn in `rows` (a digit is a level, T is tea). */
function drawn(rows: readonly string[], you: Partial<You> = {}): { game: Game; board: Board; at: (x: number, y: number) => number } {
  const cells = rows.join("");
  const mines = [...cells].map((c) => Number(c) || 0);
  const counts = Array.from({ length: 8 }, (_, i) => mines.filter((m) => m === i + 1).length);
  const size: Size = { ...normal, cols: rows[0].length, rows: rows.length, mines: mines.filter((m) => m > 0).length, night: { counts, xp: normal.night!.xp } };
  const game = makeGame(garden, size, 1, false);
  const tea = [...cells].flatMap((c, i) => (c === "T" ? [i] : []));
  const field: Field = { mines, numbers: mines.map((_, c) => garden.number(game.topology, mines, c)), tea, liars: [], sure: false };
  return { game, board: { ...emptyBoard(game), field, left: size.mines, you: { ...START, ...you } }, at: (x, y) => y * rows[0].length + x };
}

test("a night has its creatures and its tea, clear of the first cell", () => {
  for (const size of garden.sizes) {
    for (let seed = 1; seed <= 20; seed++) {
      const game = makeGame(garden, size, seed, false);
      const first = seed * 7;
      const b = reveal(game, emptyBoard(game), first)!;
      const { mines, tea } = b.field!;
      assert.deepEqual(size.night!.counts.map((_, i) => mines.filter((m) => m === i + 1).length), size.night!.counts);
      assert.equal(new Set(tea).size, FLASKS);
      assert.ok(tea.every((c) => mines[c] === 0));
      assert.ok([first, ...game.topology.neighbors(first)].every((c) => mines[c] === 0 && !tea.includes(c) && b.open[c]));
      assert.equal(b.left, size.mines);
      assert.equal(minesLeft(game, b), size.mines);
    }
  }
});

test("every level can be reached before the last creature", () => {
  for (const { night } of garden.sizes) {
    const all = night!.counts.reduce((sum, n, i) => sum + n * (i + 1), 0);
    assert.equal(night!.xp.length, 7);
    assert.ok(night!.xp.every((x, i) => x > (night!.xp[i - 1] ?? 0)));
    assert.ok(night!.xp[6] < all - 8);
  }
});

test("a creature at your level leaves for nothing, and a bigger one costs its level", () => {
  const { game, board, at } = drawn(["103", "000", "000", "000"]);
  let b = reveal(game, board, at(0, 0))!;
  assert.deepEqual(b.you, { ...START, xp: 1 });
  assert.equal(look(b, at(0, 0)), "met");
  assert.equal(fright(board, b), null);
  const before = b;
  b = reveal(game, b, at(2, 0))!;
  assert.deepEqual(b.you, { ...START, hearts: 5, xp: 4 });
  assert.equal(fright(before, b), "A snail! That cost 3 hearts.");
  assert.equal(status(b), "won");
});

test("experience raises your level, with room for a heart and two back", () => {
  const { game, board, at } = drawn(["200", "000", "003"], { hearts: 7, xp: 44 });
  const b = reveal(game, board, at(0, 0))!;
  assert.deepEqual(b.you, { level: 2, hearts: 7, mostHearts: 9, xp: 46, tea: 0 }, "less 2 for the ant, and 2 back");
});

test("the last heart ends the night, and a creature that takes it gives nothing", () => {
  const { game, board, at } = drawn(["800", "000", "001"], { xp: 44 });
  const b = reveal(game, board, at(0, 0))!;
  assert.equal(status(b), "lost");
  assert.deepEqual([b.you!.hearts, b.you!.level, b.left], [0, 1, 2]);
  assert.equal(look(b, at(0, 0)), "exploded");
  assert.equal(look(b, at(2, 2)), "mine");
  assert.equal(fright(board, b), "A badger! That cost 8 hearts.");
  assert.equal(reveal(game, b, at(2, 2)), null);
});

test("a blank cell opens those round it, and one a creature left does too", () => {
  const { game, board, at } = drawn(["0001", "0000", "0000"]);
  assert.equal(reveal(game, board, at(0, 0))!.open.filter(Boolean).length, 11);
  assert.equal(reveal(game, board, at(3, 0))!.open.filter(Boolean).length, 4);
});

test("tea goes in the bag, and gives three hearts back", () => {
  const { game, board, at } = drawn(["T01", "001"], { hearts: 4 });
  assert.equal(drink(board), null, "none yet");
  const b = reveal(game, board, at(0, 0))!;
  assert.equal(b.you!.tea, 1);
  assert.equal(look(b, at(0, 0)), "tea");
  assert.deepEqual([drink(b)!.you!.tea, drink(b)!.you!.hearts], [0, 7]);
  assert.equal(drink({ ...b, you: { ...b.you!, hearts: 7 } })!.you!.hearts, 8);
  assert.equal(drink({ ...b, you: { ...b.you!, hearts: 8 } }), null, "nothing to mend");
});

test("a mark counts up to 8, and keeps a cell from being opened only if it's above your level", () => {
  const { game, board, at } = drawn(["200", "000", "000"], { level: 2 });
  const mark = (n: number) => Array.from({ length: n }).reduce<Board>((b) => flag(game, b, at(0, 0))!, board);
  assert.equal(mark(8).flags[0], 8);
  assert.equal(mark(9).flags[0], 0);
  assert.equal(reveal(game, mark(3), at(0, 0)), null);
  const b = reveal(game, mark(2), at(0, 0))!;
  assert.deepEqual([b.open[0], b.flags[0]], [true, 0]);
});

test("a number opens the rest when the marks and the creatures met add up to it", () => {
  const { game, board, at } = drawn(["150", "000", "003"]);
  let b = reveal(game, reveal(game, board, at(1, 1))!, at(0, 0))!;
  assert.equal(chord(game, b, at(1, 1)), null);
  for (let i = 0; i < 5; i++) b = flag(game, b, at(1, 0))!;
  for (let i = 0; i < 3; i++) b = flag(game, b, at(2, 2))!;
  b = chord(game, b, at(1, 1))!;
  assert.deepEqual(b.open.map((o, c) => (o ? -1 : c)).filter((c) => c >= 0), [at(1, 0), at(2, 2)]);
});

test("who's still out", () => {
  const { game, board, at } = drawn(["110", "000", "002"]);
  assert.deepEqual(stillOut(game.size.night!, reveal(game, board, at(0, 0))!).slice(0, 3), [1, 1, 0]);
});

test("a night is saved and restored, tea and all, and has no custom size", () => {
  let s = reduce(start(garden, easy, 3, false), { type: "press", cell: 200 });
  const { mines, tea } = s.board.field!;
  s = reduce(s, { type: "press", cell: mines.indexOf(3) });
  s = reduce(s, { type: "press", cell: tea[0] });
  s = reduce(s, { type: "tea" });
  assert.deepEqual(s.steps.at(-1), ["tea", 0]);
  const data = JSON.parse(JSON.stringify(saved(s)));
  assert.deepEqual(restore(data, MODES)!.board, s.board);
  assert.equal(restore({ ...data, size: "custom" }, MODES), null);
  s = reduce(s, { type: "undo" });
  assert.deepEqual([s.assisted, s.board.you!.tea], [false, 1], "taking back a drink isn't help");
  assert.equal(reduce(s, { type: "undo" }).assisted, true);
  assert.equal(reduce(start(classic, classic.sizes[0], 3, true), { type: "tea" }).steps.length, 0);
});

test("a cell is marked with a level, and the mark is saved, moved and taken off", () => {
  let s = reduce(start(garden, easy, 3, false), { type: "press", cell: 200 });
  const cell = s.board.open.indexOf(false);
  s = reduce(s, { type: "mark", cell, level: 6 });
  assert.equal(s.board.flags[cell], 6);
  assert.equal(reduce(s, { type: "mark", cell, level: 6 }).steps.length, s.steps.length, "the same mark again is no step");
  assert.deepEqual(restore(JSON.parse(JSON.stringify(saved(s))), MODES)!.board, s.board);
  const off = reduce(s, { type: "mark", cell, level: 0 });
  assert.equal(off.board.flags[cell], 0);
  assert.equal(reduce(off, { type: "undo" }).assisted, false);
  assert.equal(mark(s.board, cell, 9), null);
  assert.equal(mark(s.board, 200, 3), null, "it's open");
  assert.equal(restore({ ...saved(s), steps: [["mark", cell]] }, MODES), null);
  // With no cell, the keyboard's: the first key shows it.
  const shown = reduce(s, { type: "mark", cell: null, level: 2 });
  assert.equal(shown.steps.length, s.steps.length);
  assert.notEqual(shown.cursor, null);
  assert.equal(reduce(start(classic, classic.sizes[0], 3, true), { type: "mark", cell: 0, level: 1 }).steps.length, 0);
});

test("a hint is a cell that costs nothing, whatever it holds, and counts as help", () => {
  let given = 0;
  for (let seed = 1; seed <= 12; seed++) {
    let s = reduce(start(garden, normal, seed, false), { type: "press", cell: 255 });
    for (let i = 0; i < 40 && status(s.board) === "playing"; i++) {
      s = reduce(s, { type: "hint" });
      const { hint, board } = s;
      if (hint === "none" || hint === null) break;
      given++;
      assert.ok(!board.open[hint.cell] && board.field!.mines[hint.cell] <= board.you!.level);
      assert.ok(s.assisted);
      s = reduce(s, { type: "press", cell: hint.cell });
      assert.equal(s.board.you!.hearts >= board.you!.hearts, true);
    }
  }
  assert.ok(given > 40, `only ${given} hints`);
});

test("a hint counts what has left, and says so when nothing's certain", () => {
  // The 3 in the middle is all accounted for once the snail has gone.
  const { game, board, at } = drawn(["300", "000", "000"]);
  const { numbers, mines } = board.field!;
  const open = mines.map((_, c) => c === at(1, 1));
  assert.equal(findFree(game.topology, numbers, mines, open, 1, 8), null);
  open[at(0, 0)] = true;
  assert.notEqual(findFree(game.topology, numbers, mines, open, 1, 8), null);
});

test("careful play nearly always wins, and careless play finds each difficulty harder", () => {
  const GAMES = 60;
  const wins = (size: Size, player: Player) => {
    let won = 0;
    for (let seed = 1; seed <= GAMES; seed++) if (status(play(size, seed, player)) === "won") won++;
    return won / GAMES;
  };
  const within = (size: Size, player: Player, least: number, most: number) => {
    const share = wins(size, player);
    assert.ok(share >= least && share <= most, `${size.name}: won ${share}, not ${least} to ${most}`);
  };
  within(easy, CAREFUL, 0.97, 1);
  within(normal, CAREFUL, 0.92, 1);
  within(hard, CAREFUL, 0.8, 0.98);
  within(easy, SIMPLE, 0.95, 1);
  within(normal, SIMPLE, 0.7, 0.92);
  within(hard, SIMPLE, 0.4, 0.68);
  within(easy, CARELESS, 0.7, 0.92);
  within(normal, CARELESS, 0.45, 0.72);
  within(hard, CARELESS, 0.18, 0.45);
});
