// Clicking and dragging tiles, hints, shuffles, undo and redo, and a saved game
// rebuilt from its steps.

import assert from "node:assert/strict";
import { test } from "node:test";

import { available, canMatch, freeTiles, isFree } from "../src/board.ts";
import { LAYOUTS } from "../src/layouts.ts";
import { restore, saved } from "../src/save.ts";
import { type Action, reduce, type Session, start } from "../src/session.ts";
import { soundOf } from "../src/sounds.ts";
import { outcomes, record, empty, statsOf } from "../src/stats.ts";

const layout = LAYOUTS[0];
const run = (s: Session, ...actions: Action[]) => actions.reduce(reduce, s);
/** The first pair that can be taken. */
const firstPair = (s: Session) => available(s.layout, s.board)[0];

test("click a free tile to pick it, then its match to take both", () => {
  const s = start(layout, 3);
  const [a, b] = firstPair(s);
  const picked = run(s, { type: "tile", spot: a });
  assert.equal(picked.selected, a);
  const taken = run(picked, { type: "tile", spot: b });
  assert.equal(taken.selected, null);
  assert.equal(taken.board.tiles[a], null);
  assert.equal(taken.board.tiles[b], null);
  assert.equal(taken.board.moves, 1);
  assert.ok(taken.played);
  assert.deepEqual(taken.steps, [[a, b]]);
});

test("a tile that isn't free can't be picked; the picked one again puts it down", () => {
  const s = start(layout, 3);
  const blocked = s.board.tiles.findIndex((_, i) => !isFree(layout, s.board, i));
  assert.equal(run(s, { type: "tile", spot: blocked }).selected, null);
  const free = freeTiles(layout, s.board)[0];
  assert.equal(run(s, { type: "tile", spot: free }, { type: "tile", spot: free }).selected, null);
});

test("clicking a tile that doesn't match picks it instead", () => {
  const s = start(layout, 3);
  const free = freeTiles(layout, s.board);
  const [a, b] = free.flatMap((x) => free.map((y) => [x, y] as const)).find(([x, y]) => x !== y && !canMatch(layout, s.board, x, y))!;
  assert.equal(run(s, { type: "tile", spot: a }, { type: "tile", spot: b }).selected, b);
});

test("drag a tile onto its match to take both; elsewhere, nothing happens", () => {
  const s = start(layout, 3);
  const [a, b] = firstPair(s);
  assert.equal(run(s, { type: "drag", spot: a, to: b }).board.moves, 1);
  assert.equal(run(s, { type: "drag", spot: a, to: null }).board, s.board);
  const other = freeTiles(layout, s.board).find((x) => x !== a && !canMatch(layout, s.board, a, x))!;
  assert.equal(run(s, { type: "drag", spot: a, to: other }).board, s.board);
});

test("undo, redo and restart", () => {
  const s = start(layout, 3);
  const [a, b] = firstPair(s);
  const taken = run(s, { type: "tile", spot: a }, { type: "tile", spot: b });
  const undone = run(taken, { type: "undo" });
  assert.equal(undone.board, s.board);
  assert.deepEqual(undone.undone, [[a, b]]);
  assert.equal(run(undone, { type: "redo" }).board, taken.board);
  const restarted = run(taken, { type: "restart" });
  assert.deepEqual(restarted.board.tiles, s.board.tiles);
  assert.equal(run(restarted, { type: "undo" }).board, taken.board, "a restart can be undone");
  assert.equal(run(s, { type: "restart" }).steps.length, 0, "nothing to restart before a move");
});

test("hint shows a pair until the board changes", () => {
  const s = run(start(layout, 3), { type: "hint" });
  assert.ok(s.hint);
  const [a, b] = s.hint!;
  assert.ok(canMatch(layout, s.board, a, b));
  assert.deepEqual(run(s, { type: "tile", spot: a }).hint, s.hint, "picking a tile keeps it");
  assert.equal(run(s, { type: "tile", spot: a }, { type: "tile", spot: b }).hint, null);
});

test("a shuffle is a step: undone, redone, and made the same when replayed", () => {
  const s = start(layout, 3);
  const shuffled = run(s, { type: "shuffle" });
  assert.notDeepEqual(shuffled.board.tiles, s.board.tiles);
  assert.deepEqual(shuffled.steps, ["shuffle"]);
  assert.equal(run(shuffled, { type: "undo" }).board, s.board);
  const again = restore(JSON.parse(JSON.stringify(saved(shuffled))), LAYOUTS)!;
  assert.deepEqual(again.board.tiles, shuffled.board.tiles);
});

test("a saved game comes back as it was, undo history and redo too; a damaged one doesn't", () => {
  let s = start(LAYOUTS[4], 21);
  for (let i = 0; i < 6; i++) {
    const [a, b] = firstPair(s);
    s = run(s, { type: "tile", spot: a }, { type: "tile", spot: b });
  }
  s = run(s, { type: "shuffle" }, { type: "undo" }, { type: "undo" });
  const back = restore(JSON.parse(JSON.stringify(saved(s))), LAYOUTS)!;
  assert.deepEqual(back.board.tiles, s.board.tiles);
  assert.deepEqual(back.steps, s.steps);
  assert.deepEqual(back.undone, s.undone);
  assert.deepEqual(run(back, { type: "redo" }, { type: "redo" }).board.tiles, run(s, { type: "redo" }, { type: "redo" }).board.tiles);
  assert.equal(restore({ layout: "nowhere", seed: 1, steps: [] }, LAYOUTS), null);
  assert.equal(restore({ layout: "steps", seed: "x", steps: [] }, LAYOUTS), null);
  assert.equal(restore({ layout: "steps", seed: 1, steps: [[1, 2, 3]] }, LAYOUTS), null);
  // A step that no longer applies ends the replay there.
  assert.equal(restore({ layout: "steps", seed: 1, steps: [[0, 0]] }, LAYOUTS)!.steps.length, 0);
});

test("a game is played at its first pair, won when cleared, and lost when left unwon", () => {
  let s = start(LAYOUTS[4], 21);
  const a = s;
  const [p, q] = firstPair(s);
  s = run(s, { type: "tile", spot: p }, { type: "tile", spot: q });
  assert.deepEqual(outcomes(a, s), [{ kind: "played", layout: "steps" }]);
  const next = run(s, { type: "new", seed: 5 });
  assert.deepEqual(outcomes(s, next), [{ kind: "lost", layout: "steps" }]);
  // Play the rest by its plan to win.
  while (s.board.plan && s.board.plan.length > 0) {
    const [x, y] = s.board.plan[0];
    s = run(s, { type: "tile", spot: x }, { type: "tile", spot: y });
  }
  assert.ok(s.won);
  let stats = empty("steps");
  for (const o of [{ kind: "played", layout: "steps" } as const, { kind: "won", layout: "steps", shuffles: 0 } as const]) stats = record(stats, o);
  assert.deepEqual(stats, { layout: "steps", played: 1, won: 1, clean: 1, streak: 1, bestStreak: 1 });
  assert.deepEqual(statsOf({ ...stats }), stats);
  assert.equal(statsOf({ layout: "steps", played: -1 }), null);
});

test("a match and a miss each have a sound, picking and putting down have none", () => {
  const s = start(layout, 3);
  const heard = (before: Session, a: Action) => soundOf(before, reduce(before, a), a);
  const [a, b] = firstPair(s);
  const other = freeTiles(layout, s.board).find((x) => x !== a && !canMatch(layout, s.board, a, x))!;
  const blocked = s.board.tiles.findIndex((_, i) => !isFree(layout, s.board, i));
  const picked = run(s, { type: "tile", spot: a });
  assert.equal(heard(s, { type: "tile", spot: a }), null);
  assert.equal(heard(picked, { type: "tile", spot: a }), null);
  assert.equal(heard(picked, { type: "tile", spot: b }), "match");
  assert.equal(heard(picked, { type: "tile", spot: other }), "miss");
  assert.equal(heard(picked, { type: "tile", spot: blocked }), "miss");
  assert.equal(heard(s, { type: "drag", spot: a, to: b }), "match");
  assert.equal(heard(s, { type: "drag", spot: a, to: other }), "miss");
  assert.equal(heard(s, { type: "drag", spot: a, to: null }), null);
  assert.equal(heard({ ...picked, cursor: b }, { type: "press" }), "match");
  assert.equal(heard({ ...picked, cursor: other }, { type: "press" }), "miss");
  assert.equal(heard(picked, { type: "undo" }), null);
});
