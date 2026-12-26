// Clicks and keys, undo and redo, a saved game rebuilt from its steps, and the
// statistics.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { KeyEvent } from "@idealos/sdk";

import { status } from "../src/board.ts";
import { keyAction } from "../src/cursor.ts";
import { classic, customSize, MODES, piled } from "../src/modes.ts";
import { restore, saved, timeOf } from "../src/save.ts";
import { type Action, reduce, type Session, start } from "../src/session.ts";
import { empty, keyOf, outcomes, record, type Stats, statsOf, timeText, winRate } from "../src/stats.ts";
import { place, stripOf } from "../src/table.ts";

const [beginner, intermediate, expert] = classic.sizes;
const run = (s: Session, ...actions: Action[]) => actions.reduce(reduce, s);
const cells = (s: Session) => Array.from({ length: s.game.topology.count }, (_, c) => c);
const mined = (s: Session) => cells(s).filter((c) => s.board.field!.mines[c] > 0);
const began = (seed = 5, size = beginner) => run(start(classic, size, seed, true), { type: "press", cell: 40 });
/** Open every safe cell. */
const win = (s: Session) => cells(s).filter((c) => !s.board.field!.mines[c] && !s.board.open[c]).reduce((n, cell) => (n.board.open[cell] ? n : run(n, { type: "press", cell })), s);

test("a click opens a cell, a right-click flags it, and a click on a number chords", () => {
  let s = began();
  assert.deepEqual(s.steps, [["reveal", 40]]);
  assert.ok(s.played);
  const { neighbors } = s.game.topology;
  const { numbers } = s.board.field!;
  // A number with a mine and a safe closed cell by it.
  const n = cells(s).find((c) => s.board.open[c] && numbers[c] > 0 && neighbors(c).filter((x) => !s.board.open[x]).length > numbers[c])!;
  assert.equal(run(s, { type: "press", cell: n }).board, s.board, "not without its flags");
  const mines = neighbors(n).filter((c) => s.board.field!.mines[c] > 0);
  s = run(s, ...mines.map((cell): Action => ({ type: "flag", cell })), { type: "press", cell: n });
  assert.deepEqual(s.steps.at(-1), ["chord", n]);
  assert.ok(neighbors(n).every((c) => s.board.open[c] || s.board.flags[c] === 1));
  assert.equal(status(s.board) === "lost", false);
});

test("the keys: arrows show and move the cursor, Space opens, F flags", () => {
  const key = (k: string, mods: Partial<KeyEvent["mods"]> = {}) => ({ key: k, mods: { shift: false, ctrl: false, alt: false, logo: false, ...mods } }) as KeyEvent;
  assert.deepEqual(keyAction(key("ArrowUp")), { type: "cursor", dir: "up" });
  assert.deepEqual(keyAction(key(" ")), { type: "pressCursor" });
  assert.deepEqual(keyAction(key("Enter")), { type: "pressCursor" });
  assert.equal(keyAction(key("ArrowUp", { logo: true })), null);
  assert.equal(keyAction(key("f")), null, "Flag is an action (keymap.json)");
  let s = run(start(classic, beginner, 5, true), { type: "cursor", dir: "up" });
  assert.equal(s.cursor, 40, "it starts in the middle");
  s = run(s, { type: "cursor", dir: "up" }, { type: "flagCursor" });
  assert.equal(s.cursor, 31);
  assert.equal(s.board.flags[31], 1);
  s = run(s, { type: "cursor", dir: "down" }, { type: "pressCursor" });
  assert.ok(s.board.open[40]);
  assert.equal(run(s, { type: "flag", cell: 0 }).cursor, null, "a click hides it");
});

test("undo and redo, and what counts as help", () => {
  const s = began();
  const flagged = run(s, { type: "flag", cell: mined(s)[0] });
  const back = run(flagged, { type: "undo" });
  assert.equal(back.board, s.board);
  assert.equal(back.assisted, false, "taking back a flag isn't help");
  assert.equal(run(back, { type: "redo" }).board, flagged.board);
  const lost = run(s, { type: "press", cell: mined(s)[0] });
  assert.equal(status(lost.board), "lost");
  const saved = run(lost, { type: "undo" });
  assert.equal(status(saved.board), "playing");
  assert.ok(saved.assisted && saved.lost);
  const start0 = start(classic, beginner, 5, true);
  assert.equal(run(start0, { type: "undo" }), start0);
});

test("a hint shows a cell that can be told, until the board changes, and counts as help", () => {
  const ready = start(classic, beginner, 5, true);
  assert.equal(run(ready, { type: "hint" }), ready, "nothing to tell before the first cell");
  let s = began();
  for (let i = 0; i < 100 && status(s.board) === "playing"; i++) {
    s = run(s, { type: "hint" });
    assert.ok(s.hint && s.hint !== "none", "there's always one on a board that needs no guess");
    assert.equal(s.hint.mine, s.board.field!.mines[s.hint.cell] > 0, "and it's right");
    s = run(s, { type: s.hint.mine ? "flag" : "press", cell: s.hint.cell });
    assert.equal(s.hint, null);
  }
  assert.equal(status(s.board), "won", "following the hints wins");
  assert.ok(s.assisted);
});

test("a new game keeps the mode and size unless given others", () => {
  const s = run(began(5, intermediate), { type: "new", seed: 9 });
  assert.equal(s.game.size, intermediate);
  assert.equal(s.game.seed, 9);
  assert.equal(s.board.field, null);
  assert.equal(run(s, { type: "new", seed: 9, size: expert }).game.size, expert);
  const guessing = run(s, { type: "new", seed: 9, noGuess: false });
  assert.equal(guessing.game.noGuess, false);
  assert.equal(run(guessing, { type: "new", seed: 10 }).game.noGuess, false);
});

test("a saved game comes back with its board, undo history and redo", () => {
  for (const size of [beginner, customSize(12, 10, 20)]) {
    let s = began(8, size);
    const [a, b] = mined(s);
    const safe = cells(s).filter((c) => !s.board.open[c] && !s.board.field!.mines[c]);
    s = run(s, { type: "flag", cell: a }, { type: "press", cell: safe[0] }, { type: "press", cell: b }, { type: "undo" }, { type: "undo" });
    const data = JSON.parse(JSON.stringify({ ...saved(s), time: 12_345 }));
    const r = restore(data, MODES)!;
    assert.deepEqual(r.board, s.board);
    assert.deepEqual(r.past, s.past);
    assert.deepEqual(r.future, s.future);
    assert.deepEqual([r.played, r.won, r.lost, r.assisted], [true, false, true, true]);
    assert.equal(timeOf(data), 12_345);
    assert.ok(JSON.stringify(data).length < 400, "it's small");
  }
  // One saved before there was a choice was dealt without it.
  const { noGuess, ...old } = saved(run(start(classic, expert, 3, false), { type: "press", cell: 40 }));
  assert.equal(noGuess, false);
  assert.equal(restore({ ...old }, MODES)!.game.noGuess, false);
  // Undoing only flags isn't help, though restoring undoes them again.
  const flags = run(began(), { type: "flag", cell: 0 }, { type: "undo" });
  assert.equal(restore({ ...saved(flags) }, MODES)!.assisted, flags.assisted);
});

test("a damaged saved game isn't restored", () => {
  const good = { ...saved(began()) };
  assert.ok(restore(good, MODES));
  for (const bad of [{ mode: "x" }, { size: "x" }, { seed: "1" }, { steps: [["dig", 1]] }, { steps: null }, { size: "custom", cols: 1000 }]) {
    assert.equal(restore({ ...good, ...bad }, MODES), null, JSON.stringify(bad));
  }
  assert.equal(restore({ ...good, steps: [["reveal", 40], ["reveal", 9999]] }, MODES)!.steps.length, 1);
});

test("statistics: played, won, best time, and the run of wins", () => {
  const fresh = start(classic, beginner, 5, true);
  const one = run(fresh, { type: "press", cell: 40 });
  let stats: Stats = empty(keyOf(fresh));
  const go = (a: Session, b: Session, time = 0) => outcomes(a, b, time).forEach((o) => (stats = record(stats, o)));
  go(fresh, one);
  assert.deepEqual([stats.played, stats.won], [1, 0]);
  const won = win(one);
  assert.equal(status(won.board), "won");
  go(one, won, 42_000);
  go(fresh, one);
  go(one, won, 50_000);
  assert.deepEqual([stats.played, stats.won, stats.best, stats.streak, stats.bestStreak], [2, 2, 42_000, 2, 2]);
  // Lost, taken back and won: a win with help, and the run is over.
  const lost = run(one, { type: "press", cell: mined(one)[0] });
  const back = run(lost, { type: "undo" });
  const helped = win(back);
  go(fresh, one);
  go(one, lost);
  go(lost, back);
  go(back, helped, 1000);
  assert.deepEqual([stats.played, stats.won, stats.assisted, stats.best, stats.streak, stats.bestStreak], [3, 3, 1, 42_000, 0, 2]);
  assert.equal(winRate(stats), "100%");
  assert.deepEqual(statsOf({ ...stats }), stats);
  assert.equal(statsOf({ ...stats, best: "fast" }), null);
});

test("a game left unfinished ends the run; one not begun, or finished, doesn't", () => {
  const next = (s: Session) => outcomes(s, run(s, { type: "new", seed: 6 }), 0).map((o) => o.kind);
  assert.deepEqual(next(began()), ["lost"]);
  assert.deepEqual(next(start(classic, beginner, 5, true)), []);
  assert.deepEqual(next(win(began())), []);
});

test("times, and the board in the window", () => {
  assert.deepEqual([0, 7999, 750_000, 3_723_000].map(timeText), ["0:00", "0:07", "12:30", "1:02:03"]);
  for (const size of classic.sizes) {
    const t = classic.topology(size.cols, size.rows);
    const p = place(t, { width: 900, height: 576 });
    assert.ok(p.x >= 0 && p.x + t.width * p.cell <= 900 && p.y >= 0 && p.y + t.height * p.cell <= 576);
  }
});

test("in every mode and size, the board grows with the window and fills it one way", () => {
  // The window's first size, big, very wide, very tall and small, less the toolbar.
  const areas = [[900, 576], [1800, 956], [3440, 1316], [900, 1900], [700, 440]].map(([width, height]) => ({ width, height }));
  for (const mode of MODES) {
    for (const size of mode.sizes) {
      const t = mode.topology(size.cols, size.rows);
      const cells = (n: number) => n + 2 * stripOf(t);
      for (const area of areas) {
        const p = place(t, area);
        const [w, h] = [cells(t.width) * p.cell, cells(t.height) * p.cell];
        const at = `${mode.id} ${size.id} ${area.width}x${area.height}: ${p.cell}`;
        assert.ok(p.x >= 0 && p.x + w <= area.width && p.y >= 0 && p.y + h <= area.height, `${at} fits`);
        // A cell one pixel bigger wouldn't, with a margin of 16 on each side.
        assert.ok(w + cells(t.width) > area.width - 32 || h + cells(t.height) > area.height - 32, `${at} is as big as fits`);
      }
      const [first, big] = [place(t, areas[0]), place(t, { width: 1800, height: 1152 })];
      assert.ok(big.cell >= 2 * first.cell, `${mode.id} ${size.id}: ${first.cell} to ${big.cell}`);
    }
  }
});

test("lines and corners stay as they are on small cells, and thicken with big ones", () => {
  const t = classic.topology(9, 9);
  assert.equal(place(t, { width: 400, height: 400 }).scale, 1);
  assert.equal(place(t, { width: 896, height: 896 }).scale, 2);
});

test("piled mines: the settings are kept for the next game and in a saved one, and Hint knows them", () => {
  const piles = { most: 3, often: "many" } as const;
  let s = reduce(start(classic, classic.sizes[0], 5, true), { type: "new", seed: 9, mode: piled, size: piled.sizes[0], piles });
  assert.deepEqual(reduce(s, { type: "new", seed: 10 }).game.piles, piles);
  assert.equal(reduce(s, { type: "new", seed: 10, mode: classic }).game.piles, null);
  s = reduce(s, { type: "press", cell: 40 });
  for (let i = 0; status(s.board) === "playing"; i++) {
    assert.ok(i < 300);
    s = reduce(s, { type: "hint" });
    assert.ok(s.hint !== null && s.hint !== "none");
    const { cell, mine, count } = s.hint;
    assert.equal(s.board.field!.mines[cell] > 0, mine);
    if (count !== null) assert.equal(s.board.field!.mines[cell], count);
    s = reduce(s, { type: mine ? "flag" : "press", cell });
  }
  assert.equal(status(s.board), "won", "by hints alone");
  const data = { ...saved(s) };
  assert.deepEqual(restore(data, MODES)!.board, s.board);
  for (const bad of [{ most: 4 }, { often: "toString" }, { most: undefined }]) assert.equal(restore({ ...data, ...bad }, MODES), null);
});
