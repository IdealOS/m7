// Liar mode: one number in each block is off by one, told at the end; suspects.

import assert from "node:assert/strict";
import { test } from "node:test";

import { amount, type Board, emptyBoard, flag, type Game, layField, look, makeGame, minesLeft, reveal, status } from "../src/board.ts";
import { LIAR_BLOCK, blockLines } from "../src/liars.ts";
import { classic, customSize, liar, MODES } from "../src/modes.ts";
import { restore, saved } from "../src/save.ts";
import { reduce, start } from "../src/session.ts";

const [beginner] = liar.sizes;
const begun = (seed: number): { game: Game; board: Board } => {
  const game = makeGame(liar, beginner, seed, true);
  return { game, board: reveal(game, emptyBoard(game), 36)! };
};

test("each block with numbers has exactly one that's off by one, and still could be true", () => {
  for (const size of [...liar.sizes, customSize(18, 10, 25)]) {
    for (let seed = 1; seed <= 60; seed++) {
      const game = makeGame(liar, size, seed, true);
      const { topology } = game;
      const field = layField(game, seed % topology.count);
      const { mines, numbers, liars } = field;
      const blocks = new Map<string, { numbers: number; lies: number }>();
      numbers.forEach((n, cell) => {
        const id = `${Math.floor((cell % size.cols) / LIAR_BLOCK)},${Math.floor(cell / size.cols / LIAR_BLOCK)}`;
        const block = blocks.get(id) ?? { numbers: 0, lies: 0 };
        blocks.set(id, block);
        if (mines[cell] > 0) return;
        const truth = classic.number(topology, mines, cell);
        assert.equal(n === 0, truth === 0, "a blank is always true, and never a lie");
        if (truth === 0) return;
        block.numbers++;
        assert.ok(n <= topology.neighbors(cell).length);
        assert.equal(liars.includes(cell), n !== truth);
        if (n === truth) return;
        assert.equal(Math.abs(n - truth), 1);
        block.lies++;
      });
      for (const [id, b] of blocks) assert.equal(b.lies, b.numbers > 0 ? 1 : 0, `block ${id} of seed ${seed}`);
      assert.deepEqual(layField(game, seed % topology.count), field, "the same seed tells the same lies");
    }
  }
});

test("other modes tell no lies", () => {
  for (const mode of MODES.filter((m) => !m.lies)) assert.deepEqual(layField(makeGame(mode, mode.sizes[0], 4, false), 30).liars, []);
});

test("a number can be suspected and cleared, which gives nothing away and isn't a flag", () => {
  const { game, board } = begun(3);
  const { numbers } = board.field!;
  const cell = numbers.findIndex((n, c) => n > 0 && board.open[c]);
  const doubted = flag(game, board, cell)!;
  assert.deepEqual([look(board, cell), look(doubted, cell), amount(doubted, cell)], ["number", "doubt", numbers[cell]]);
  assert.equal(minesLeft(game, doubted), minesLeft(game, board));
  assert.equal(look(flag(game, doubted, cell)!, cell), "number");
  assert.equal(flag(game, board, 36), null, "not a blank");
  const plain = makeGame(classic, classic.sizes[0], 3, false);
  const b = reveal(plain, emptyBoard(plain), 40)!;
  assert.equal(flag(plain, b, b.field!.numbers.findIndex((n, c) => n > 0 && b.open[c])), null, "nor in another mode");
});

test("the liars are told when the game is over, won or lost, and not before", () => {
  const { game, board } = begun(5);
  const { mines, liars } = board.field!;
  assert.ok(liars.length > 0 && liars.every((c) => look(board, c) !== "liar"));
  const lost = reveal(game, board, mines.indexOf(1))!;
  assert.equal(status(lost), "lost");
  assert.ok(liars.every((c) => look(lost, c) === "liar"));
  const won = mines.reduce<Board>((b, m, c) => (m > 0 || b.open[c] ? b : reveal(game, b, c)!), board);
  assert.equal(status(won), "won");
  assert.deepEqual(mines.flatMap((_, c) => (look(won, c) === "liar" ? [c] : [])), [...liars].sort((a, b) => a - b));
});

test("a liar game is saved with its suspects, and has no hint", () => {
  let s = reduce(start(liar, beginner, 7, true), { type: "press", cell: 36 });
  const cell = s.board.field!.numbers.findIndex((n, c) => n > 0 && s.board.open[c]);
  s = reduce(s, { type: "flag", cell });
  assert.deepEqual(restore(JSON.parse(JSON.stringify(saved(s))), MODES)!.board, s.board);
  assert.deepEqual(s.board.doubts, [cell]);
  assert.equal(reduce(s, { type: "hint" }), s);
  assert.equal(reduce(s, { type: "undo" }).assisted, false);
});

test("lines go between blocks, not round the board", () => {
  assert.equal(blockLines(liar.topology(8, 8), 10), "M40 0V80M0 40H80");
});
