// The daily puzzle: the same board everywhere on a date, one result a day, and
// the run of days.

import assert from "node:assert/strict";
import { test } from "node:test";

import { layField, makeDaily, reveal, status } from "../src/board.ts";
import { type Day, dayBefore, daySeed, isDay } from "../src/daily.ts";
import { daily, MODES } from "../src/modes.ts";
import { restore, saved } from "../src/save.ts";
import { type Action, reduce, type Session, start } from "../src/session.ts";
import { classic } from "../src/modes.ts";
import { dayOf, empty, keyOf, outcomes, record, runOfDays, type Stats, statsOf } from "../src/stats.ts";

const run = (s: Session, ...actions: Action[]) => actions.reduce(reduce, s);
const begun = (date: string, practice = false) =>
  run(start(classic, classic.sizes[0], 1, true), { type: "daily", mode: daily, date, practice }, { type: "press", cell: 136 });
const mine = (s: Session) => s.board.field!.mines.indexOf(1);
const win = (s: Session) => s.board.open.reduce((n, _, cell) => (n.board.open[cell] || n.board.field!.mines[cell] ? n : run(n, { type: "press", cell })), s);
/** The statistics after going from `a` to `b` in `time`. */
const count = (stats: Stats, a: Session, b: Session, time = 1000) => outcomes(a, b, time).reduce(record, stats);
const key = { mode: "daily", size: "daily" };

test("two devices on one date get the same board, which needs no guess", () => {
  const a = begun("2026-12-21");
  const b = begun("2026-12-21");
  assert.deepEqual(a.board.field, b.board.field);
  assert.ok(a.board.field!.sure);
  // Pinned: an app update that changed it would give devices different boards.
  assert.deepEqual(a.board.field!.mines.flatMap((m, c) => (m ? [c] : [])).slice(0, 8), [7, 8, 9, 12, 20, 26, 28, 30]);
  assert.notDeepEqual(begun("2026-12-22").board.field!.mines, a.board.field!.mines);
});

test("a year of puzzles all need no guess", () => {
  for (let date = "2027-12-31"; date > "2026-12-31"; date = dayBefore(date)) {
    const game = makeDaily(daily, date);
    assert.ok(layField(game, game.start!).sure, date);
  }
});

test("it can only be begun from its own cell", () => {
  const game = makeDaily(daily, "2026-12-21");
  assert.equal(game.start, 136);
  const s = run(begun("2026-12-21"), { type: "undo" });
  assert.equal(reveal(game, s.board, 0), null);
  assert.ok(reveal(game, s.board, 136));
});

test("days", () => {
  assert.equal(dayBefore("2027-01-01"), "2026-12-31");
  assert.equal(dayBefore("2028-03-01"), "2028-02-29");
  assert.equal(daySeed("2026-12-21"), 20261221);
  assert.ok(isDay("2026-12-21"));
  for (const bad of ["2026-02-30", "2026-13-01", "today", 20261221, null]) assert.equal(isDay(bad), false);
});

test("the first finished try counts, and the rest are practice", () => {
  const s = begun("2026-12-21");
  const won = win(s);
  assert.equal(status(won.board), "won");
  let stats = count(empty(key), s, won, 90_000);
  assert.deepEqual([stats.played, stats.won, stats.best, stats.streak, stats.bestStreak], [1, 1, 90_000, 1, 1]);
  assert.deepEqual(dayOf(stats, "2026-12-21"), { date: "2026-12-21", won: true, time: 90_000, assisted: false });
  const again = begun("2026-12-21", true);
  assert.equal(count(stats, again, win(again), 10), stats, "practice");
  assert.equal(count(stats, s, won, 10), stats, "the same day twice");
  // Lost, taken back and won: the loss was the result.
  const next = begun("2026-12-22");
  const lost = run(next, { type: "press", cell: mine(next) });
  stats = count(stats, next, lost);
  assert.equal(count(stats, lost, run(lost, { type: "undo" })), stats);
  assert.equal(count(stats, run(lost, { type: "undo" }), win(run(lost, { type: "undo" }))), stats);
  assert.deepEqual([stats.played, stats.won, stats.streak, stats.bestStreak], [2, 1, 0, 1]);
  assert.equal(dayOf(stats, "2026-12-22")!.won, false);
});

test("leaving a daily puzzle unfinished counts for nothing, but leaving another game for it ends that run", () => {
  const s = begun("2026-12-21");
  assert.deepEqual(outcomes(s, run(s, { type: "new", seed: 3, mode: classic, size: classic.sizes[0] }), 0), []);
  const other = run(start(classic, classic.sizes[0], 1, true), { type: "press", cell: 0 });
  assert.deepEqual(outcomes(other, run(other, { type: "daily", mode: daily, date: "2026-12-21", practice: false }), 0).map((o) => o.kind), ["lost"]);
});

test("the run of days goes on day after day, and a missed day resets it", () => {
  const day = (date: string, more: Partial<Day> = {}) => ({ ...key, kind: "day", day: { date, won: true, time: 60_000, assisted: false, ...more } }) as const;
  let stats = [day("2026-12-19"), day("2026-12-20"), day("2026-12-21")].reduce(record, empty(key));
  assert.equal(stats.streak, 3);
  assert.equal(runOfDays(stats, "2026-12-21"), 3);
  assert.equal(runOfDays(stats, "2026-12-22"), 3, "today's may still be solved");
  assert.equal(runOfDays(stats, "2026-12-23"), 0, "the 22nd was missed");
  stats = record(stats, day("2026-12-23"));
  assert.deepEqual([stats.streak, stats.bestStreak], [1, 3]);
  stats = record(stats, day("2026-12-24", { assisted: true, time: 5 }));
  assert.deepEqual([stats.streak, stats.best, stats.assisted], [1, 60_000, 1], "one with help keeps the run but doesn't add to it");
  assert.deepEqual(stats.days.map((d) => d.date), ["2026-12-24", "2026-12-23", "2026-12-21", "2026-12-20", "2026-12-19"]);
  assert.deepEqual(statsOf(JSON.parse(JSON.stringify(stats))), stats);
  assert.equal(statsOf({ ...stats, days: [{ date: "x" }] }), null);
  const { days: _, ...old } = stats;
  assert.deepEqual(statsOf({ ...old })!.days, [], "statistics from before there were days");
});

test("a saved daily puzzle comes back as that day's", () => {
  for (const practice of [false, true]) {
    const s = run(begun("2026-12-21", practice), { type: "flag", cell: 0 });
    const r = restore(JSON.parse(JSON.stringify(saved(s))), MODES)!;
    assert.deepEqual(r.board, s.board);
    assert.deepEqual([r.game.date, r.practice], ["2026-12-21", practice]);
    assert.deepEqual(keyOf(r), key);
  }
  assert.equal(restore({ ...saved(begun("2026-12-21")), date: "never" }, MODES), null);
});
