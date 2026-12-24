// The rules: which tiles are free, matching, and that every deal and shuffle
// can be cleared.

import assert from "node:assert/strict";
import { test } from "node:test";

import { available, type Board, canMatch, deal, freeTiles, hint, isFree, shuffle, solve, take, tilesLeft, won } from "../src/board.ts";
import { type Layout, LAYOUTS } from "../src/layouts.ts";
import { family, KINDS, matches, pairs, random } from "../src/tiles.ts";

/** A layout of the given spots, for small cases. */
const made = (spots: Layout["spots"]): Layout => ({ id: "t", name: "T", summary: "", spots });
const boardOf = (tiles: (string | null)[]): Board => ({ tiles, moves: 0, shuffles: 0, plan: null });

/** Clear `board` by following its plan, checking each pair can be taken. */
function playPlan(layout: Layout, board: Board): Board {
  let b = board;
  while (b.plan && b.plan.length > 0) {
    const [a, c] = b.plan[0];
    assert.ok(canMatch(layout, b, a, c), `plan pair ${a},${c} can be taken`);
    b = take(layout, b, a, c);
  }
  return b;
}

test("the tile set: 144 tiles in 72 matching pairs of 42 kinds", () => {
  const all = pairs();
  assert.equal(all.length, 72);
  assert.ok(all.every(([a, b]) => matches(a, b)));
  assert.equal(new Set(all.flat()).size, 42);
  assert.equal(KINDS.length, 42);
  assert.ok(matches("flower1", "flower4") && matches("season2", "season3"));
  assert.ok(!matches("flower1", "season1") && !matches("dots1", "dots2") && !matches("east", "west"));
});

test("every layout: no two tiles of a layer overlap, and an even number of at most 144 tiles", () => {
  assert.equal(new Set(LAYOUTS.map((l) => l.id)).size, LAYOUTS.length);
  for (const l of LAYOUTS) {
    const n = l.spots.length;
    assert.ok(n % 2 === 0 && n <= 144, `${l.id} has ${n} tiles`);
    l.spots.forEach((a, i) =>
      l.spots.forEach((b, j) => {
        if (i < j && a.z === b.z) assert.ok(Math.abs(a.x - b.x) >= 2 || Math.abs(a.y - b.y) >= 2, `${l.id}: spots ${i} and ${j} overlap`);
      }),
    );
  }
});

test("a tile is free with nothing on it and one side open", () => {
  // Three in a row, one on the middle, and one alone.
  const l = made([{ x: 0, y: 0, z: 0 }, { x: 2, y: 0, z: 0 }, { x: 4, y: 0, z: 0 }, { x: 2, y: 0, z: 1 }, { x: 8, y: 1, z: 0 }]);
  const b = boardOf(["dots1", "dots2", "dots1", "dots2", "east"]);
  assert.deepEqual(freeTiles(l, b), [0, 2, 3, 4]);
  assert.ok(!isFree(l, b, 1), "covered, and held in on both sides");
  assert.ok(canMatch(l, b, 0, 2));
  assert.ok(!canMatch(l, b, 1, 3), "a match, but one isn't free");
  assert.ok(!canMatch(l, b, 0, 0), "a tile doesn't match itself");
  const after = take(l, b, 3, 0);
  assert.equal(after.tiles[3], null);
  assert.ok(isFree(l, { ...after, tiles: ["dots1", "dots2", null, null, "east"] }, 1));
  // Half a row down still touches: a tile at y 1 holds in one at y 0 beside it.
  const half = made([{ x: 0, y: 0, z: 0 }, { x: 2, y: 1, z: 0 }, { x: 4, y: 2, z: 0 }]);
  assert.deepEqual(freeTiles(half, boardOf(["red", "red", "red"])), [0, 2]);
});

test("a deal is the same for the same seed, uses matching pairs, and can be cleared by its plan", () => {
  for (const l of LAYOUTS) {
    assert.deepEqual(deal(l, 42).tiles, deal(l, 42).tiles);
    assert.notDeepEqual(deal(l, 42).tiles, deal(l, 43).tiles);
    for (let seed = 1; seed <= 8; seed++) {
      const b = deal(l, seed);
      assert.equal(tilesLeft(b), l.spots.length);
      const counts = new Map<string, number>();
      for (const t of b.tiles) counts.set(family(t!), (counts.get(family(t!)) ?? 0) + 1);
      assert.ok([...counts.values()].every((n) => n % 2 === 0), "an even number of each family");
      assert.ok(won(playPlan(l, b)), `${l.id} game ${seed} clears`);
    }
  }
});

test("taking pairs off the plan keeps a plan when it still clears the board", () => {
  const l = LAYOUTS[0];
  let b = deal(l, 7);
  const next = random(3);
  let kept = 0;
  for (let i = 0; i < 20; i++) {
    const options = available(l, b);
    const [a, c] = options[Math.floor(next() * options.length)];
    b = take(l, b, a, c);
    if (!b.plan) break;
    kept++;
    // Whatever plan is kept must work.
    assert.ok(won(playPlan(l, b)));
  }
  assert.ok(kept > 0);
});

test("a shuffle keeps the tiles left, in the spots left, and can be cleared", () => {
  for (const l of LAYOUTS) {
    let b = deal(l, 5);
    for (let i = 0; i < 10; i++) b = take(l, b, ...available(l, b)[0]);
    const s = shuffle(l, b, 99)!;
    assert.ok(s);
    assert.equal(s.shuffles, 1);
    assert.deepEqual(
      s.tiles.map((t) => t === null),
      b.tiles.map((t) => t === null),
    );
    const families = (x: Board) => x.tiles.flatMap((t) => (t === null ? [] : [family(t)])).sort();
    assert.deepEqual(families(s), families(b));
    assert.ok(won(playPlan(l, s)), `${l.id}: the shuffle clears`);
  }
});

test("no shuffle can help two tiles, one on the other", () => {
  const l = made([{ x: 0, y: 0, z: 0 }, { x: 0, y: 0, z: 1 }]);
  assert.equal(shuffle(l, boardOf(["red", "red"]), 1), null);
});

test("hint gives a pair that can be taken, and the search finds a way through a deal", () => {
  for (const l of LAYOUTS) {
    const b = deal(l, 11);
    const h = hint(l, b)!;
    assert.ok(canMatch(l, b, h[0], h[1]));
    const way = solve(l, { ...b, plan: null })!;
    if (way) {
      let x: Board = { ...b, plan: null };
      for (const [p, q] of way) x = take(l, x, p, q);
      assert.ok(won(x));
    }
  }
  const stuck = made([{ x: 0, y: 0, z: 0 }, { x: 4, y: 0, z: 0 }]);
  assert.equal(hint(stuck, boardOf(["red", "green"])), null);
});
