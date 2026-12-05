// Saving the game as its seed and steps, and the statistics.

import assert from "node:assert/strict";
import { test } from "node:test";

import { GAMES } from "../src/games.ts";
import { freecell } from "../src/games/freecell.ts";
import { klondike } from "../src/games/klondike.ts";
import { restore, saved } from "../src/save.ts";
import { type Action, reduce, type Session, start } from "../src/session.ts";
import { empty, outcomes, record, statsOf, winRate } from "../src/stats.ts";

/** The first move the rules allow in `s`, as the clicks that make it, if any. */
function someMove(s: Session): Action[] | null {
  const { piles } = s.state;
  for (let from = 0; from < piles.length; from++) {
    for (let index = 0; index < piles[from].cards.length; index++) {
      if (!s.rules.canPick(s.state, from, index)) continue;
      for (let to = 0; to < piles.length; to++) {
        if (to !== from && s.rules.canDrop(s.state, { from, index, to })) {
          return [{ type: "card", id: piles[from].cards[index].card.id }, { type: "pile", pile: to }];
        }
      }
    }
  }
  return null;
}

/** A Klondike game with moves, stock deals, a restart and an undo in it. */
function played(): Session {
  let s = start(klondike, 2024, "draw3");
  const act = (a: Action) => (s = reduce(s, a));
  for (let i = 0; i < 12; i++) {
    const clicks = i % 3 === 2 ? null : someMove(s);
    (clicks ?? [{ type: "pile", pile: 0 } as const]).forEach(act);
  }
  act({ type: "restart" });
  act({ type: "pile", pile: 0 });
  for (const a of someMove(s) ?? []) act(a);
  act({ type: "pile", pile: 0 });
  act({ type: "undo" });
  return s;
}

test("a saved game comes back with its cards, undo history and redo", () => {
  const s = played();
  assert.ok(s.steps.length > 10 && s.undone.length === 1, "the game played has steps, a restart and an undo");
  const back = restore(JSON.parse(JSON.stringify(saved(s))), GAMES)!;
  assert.deepEqual(back.state, s.state);
  assert.deepEqual(back.past, s.past);
  assert.deepEqual(back.future, s.future);
  assert.deepEqual(back.steps, s.steps);
  assert.deepEqual(reduce(back, { type: "redo" }).state, reduce(s, { type: "redo" }).state, "redo works the same");
  let undone = back;
  for (let i = 0; i < s.steps.length; i++) undone = reduce(undone, { type: "undo" });
  assert.deepEqual(undone.state, klondike.deal(2024, "draw3"), "and undo goes back to the deal");
});

test("a saved game is small: the seed and steps, not the cards", () => {
  assert.ok(JSON.stringify(saved(played())).length < 600);
});

test("a damaged or unknown saved game isn't restored, and steps that don't apply end the replay", () => {
  const good = saved(start(freecell, 5));
  assert.ok(restore({ ...good }, GAMES));
  assert.equal(restore({ ...good, game: "canasta" }, GAMES), null);
  assert.equal(restore({ ...good, variant: "draw3" }, GAMES), null, "FreeCell has no variants");
  assert.equal(restore({ ...good, seed: "5" }, GAMES), null);
  assert.equal(restore({ ...good, steps: [[1, 2]] }, GAMES), null);
  assert.equal(restore({ ...good, steps: "no" }, GAMES), null);
  const s = restore({ ...good, steps: [[99, 0, 1], "stock"] }, GAMES)!;
  assert.equal(s.steps.length, 0, "pile 99 doesn't exist, so nothing after it is made");
  assert.deepEqual(s.state, freecell.deal(5, ""));
});

test("a game counted as played or won stays counted when restored", () => {
  const s = restore({ ...saved(start(freecell, 5)), played: true, won: true }, GAMES)!;
  assert.ok(s.played && s.won);
});

test("a game counts as played at its first move, once; a restart doesn't count again", () => {
  const s = start(klondike, 3);
  const moved = reduce(s, { type: "pile", pile: 0 });
  assert.deepEqual(outcomes(s, moved), [{ kind: "played", game: "klondike", variant: "draw1" }]);
  const restarted = reduce(moved, { type: "restart" });
  assert.deepEqual(outcomes(moved, restarted), []);
  assert.deepEqual(outcomes(s, reduce(s, { type: "card", id: "nothing" })), [], "a pick-up isn't a move");
});

test("leaving a game played but not won ends the run of wins; leaving an unplayed one doesn't", () => {
  const fresh = start(klondike, 3);
  const playedGame = { ...fresh, played: true };
  const next = reduce(playedGame, { type: "new", seed: 4 });
  assert.deepEqual(outcomes(playedGame, next), [{ kind: "lost", game: "klondike", variant: "draw1" }]);
  assert.deepEqual(outcomes(fresh, reduce(fresh, { type: "new", seed: 4, rules: freecell })), []);
  const wonGame = { ...fresh, played: true, won: true };
  assert.deepEqual(outcomes(wonGame, reduce(wonGame, { type: "new", seed: 4 })), [], "a won game isn't lost");
});

test("a win counts once, even if undone and made again", () => {
  const a = { ...start(freecell, 1), played: true };
  const b = { ...a, won: true, state: { ...a.state, moves: 87 } };
  assert.deepEqual(outcomes(a, b), [{ kind: "won", game: "freecell", variant: "", moves: 87 }]);
  assert.deepEqual(outcomes(b, { ...b, state: a.state }), [], "undone: still won");
  assert.deepEqual(outcomes({ ...b, state: a.state }, b), []);
});

test("statistics count games, wins, the fewest moves and runs of wins", () => {
  const key = { game: "klondike", variant: "draw1" };
  let s = empty("klondike", "draw1");
  const win = (moves: number) => {
    s = record(record(s, { kind: "played", ...key }), { kind: "won", ...key, moves });
  };
  win(120);
  win(95);
  s = record(record(s, { kind: "played", ...key }), { kind: "lost", ...key });
  win(130);
  assert.deepEqual(s, { ...key, played: 4, won: 3, best: 95, streak: 1, bestStreak: 2 });
  assert.equal(winRate(s), "75%");
  assert.equal(winRate(empty("golf", "")), "0%");
});

test("a statistics document is read only if it holds whole counts", () => {
  const good = { ...empty("golf", ""), played: 2 };
  assert.deepEqual(statsOf(good), good);
  assert.equal(statsOf({ ...good, played: -1 }), null);
  assert.equal(statsOf({ ...good, won: "3" }), null);
  assert.equal(statsOf({ ...good, game: 7 }), null);
});
