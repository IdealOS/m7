// The rules: which tiles are free, matching pairs away, and dealing. A tile is
// free when no tile lies on it and its left or right side is open: no tile of
// its own layer touches it there. Two free tiles that match can be taken away.
//
// Every deal can be cleared. It's made backwards: take away two free tiles of
// the empty layout at random, again and again until none are left (trying
// again on the rare dead end), then give each pair taken a matching pair of
// faces. Taking the pairs in that order clears the board, since being free
// depends only on where tiles are, not their faces. Shuffling the tiles left
// does the same over the spots still filled, so it never leaves a board that
// can't be cleared if any can.
//
// A board is never changed in place: a move gives a new one, so undo is keeping
// the old boards.

import type { Layout } from "./layouts.ts";
import { family, type Kind, matches, pairs, random, shuffled } from "./tiles.ts";

export interface Board {
  /** Each of the layout's spots' tile, or null once taken away. */
  readonly tiles: readonly (Kind | null)[];
  /** Pairs taken away. */
  readonly moves: number;
  /** Times the tiles left were shuffled. */
  readonly shuffles: number;
  /** A way to clear the board, pair by pair, if one is known: the order it was
   * dealt in, kept up as pairs are taken. Null once a move strays from every
   * way kept (the board may still be clearable: see `solve`). */
  readonly plan: readonly Pair[] | null;
}

/** Two spots, whose tiles are taken together. */
export type Pair = readonly [number, number];

/** For each spot, the spots that lie on it and that it lies on, and those
 * touching its left and right sides. */
interface Links {
  readonly above: readonly (readonly number[])[];
  readonly below: readonly (readonly number[])[];
  readonly left: readonly (readonly number[])[];
  readonly right: readonly (readonly number[])[];
}

const linked = new WeakMap<Layout, Links>();

function links(layout: Layout): Links {
  const known = linked.get(layout);
  if (known) return known;
  const s = layout.spots;
  const above: number[][] = s.map(() => []);
  const below: number[][] = s.map(() => []);
  const left: number[][] = s.map(() => []);
  const right: number[][] = s.map(() => []);
  s.forEach((a, i) =>
    s.forEach((b, j) => {
      const dx = b.x - a.x;
      const dy = Math.abs(b.y - a.y);
      if (i === j || dy >= 2) return;
      if (b.z > a.z && Math.abs(dx) < 2) above[i].push(j);
      if (b.z < a.z && Math.abs(dx) < 2) below[i].push(j);
      if (b.z === a.z && dx === -2) left[i].push(j);
      if (b.z === a.z && dx === 2) right[i].push(j);
    }),
  );
  const made = { above, below, left, right };
  linked.set(layout, made);
  return made;
}

/** Whether spot `i` holds a tile that's free, where `here(j)` says if spot `j` holds one. */
function freeAt(layout: Layout, here: (j: number) => boolean, i: number): boolean {
  if (!here(i)) return false;
  const { above, left, right } = links(layout);
  if (above[i].some(here)) return false;
  return !left[i].some(here) || !right[i].some(here);
}

export function isFree(layout: Layout, board: Board, i: number): boolean {
  return freeAt(layout, (j) => board.tiles[j] != null, i);
}

/** The spots of the free tiles. */
export function freeTiles(layout: Layout, board: Board): number[] {
  return board.tiles.flatMap((_, i) => (isFree(layout, board, i) ? [i] : []));
}

/** Whether the tiles at `a` and `b` can be taken away together. */
export function canMatch(layout: Layout, board: Board, a: number, b: number): boolean {
  const ka = board.tiles[a];
  const kb = board.tiles[b];
  return a !== b && ka != null && kb != null && matches(ka, kb) && isFree(layout, board, a) && isFree(layout, board, b);
}

/** Every pair that can be taken away now. */
export function available(layout: Layout, board: Board): [number, number][] {
  const free = freeTiles(layout, board);
  const out: [number, number][] = [];
  free.forEach((a, i) => {
    for (const b of free.slice(i + 1)) if (matches(board.tiles[a]!, board.tiles[b]!)) out.push([a, b]);
  });
  return out;
}

/** The tiles with those at `a` and `b` taken away. */
function without(tiles: readonly (Kind | null)[], a: number, b: number): (Kind | null)[] {
  return tiles.map((t, i) => (i === a || i === b ? null : t));
}

/** `board` with the tiles at `a` and `b` taken away (they must match: see `canMatch`). */
export function take(layout: Layout, board: Board, a: number, b: number): Board {
  const tiles = without(board.tiles, a, b);
  return { tiles, moves: board.moves + 1, shuffles: board.shuffles, plan: board.plan && replan(layout, tiles, board.plan, a, b) };
}

/** Whether taking `plan`'s pairs in turn clears `tiles`. */
function clears(layout: Layout, tiles: readonly (Kind | null)[], plan: readonly Pair[]): boolean {
  let now = tiles;
  for (const [a, b] of plan) {
    const ka = now[a];
    const kb = now[b];
    const here = (j: number) => now[j] !== null;
    if (ka == null || kb == null || !matches(ka, kb) || !freeAt(layout, here, a) || !freeAt(layout, here, b)) return false;
    now = without(now, a, b);
  }
  return now.every((t) => t === null);
}

/** `plan` after the pair `a`, `b` was taken, leaving `tiles`: without that pair
 * if it was one of the plan's. Taking tiles only ever frees others, so the rest
 * still works. If `a` and `b` were of two of its pairs, their partners match
 * each other, and take their place as a pair in the later one's turn, if that
 * still clears the board; else null. */
function replan(layout: Layout, tiles: readonly (Kind | null)[], plan: readonly Pair[], a: number, b: number): Pair[] | null {
  const at = (x: number) => plan.findIndex((p) => p[0] === x || p[1] === x);
  const ia = at(a);
  const ib = at(b);
  if (ia < 0 || ib < 0) return null;
  if (ia === ib) return plan.filter((_, i) => i !== ia);
  const partner = (i: number, x: number) => (plan[i][0] === x ? plan[i][1] : plan[i][0]);
  const joined: Pair = [partner(ia, a), partner(ib, b)];
  const late = Math.max(ia, ib);
  const out = plan.flatMap((p, i) => (i === late ? [joined] : i === ia || i === ib ? [] : [p]));
  return clears(layout, tiles, out) ? out : null;
}

export function tilesLeft(board: Board): number {
  return board.tiles.reduce((n, t) => (t === null ? n : n + 1), 0);
}

export function won(board: Board): boolean {
  return board.tiles.every((t) => t === null);
}

/** How many times a deal or shuffle starts over after a dead end before giving up. */
const TRIES = 400;

/** Faces for the spots `filled` from `faces` (matching pairs, one per two spots),
 * placed so the board can be cleared, and the order that clears it; null if no
 * try found a way. */
function arrange(
  layout: Layout,
  filled: readonly boolean[],
  faces: readonly (readonly [Kind, Kind])[],
  next: () => number,
): { tiles: (Kind | null)[]; plan: Pair[] } | null {
  for (let attempt = 0; attempt < TRIES; attempt++) {
    const here = [...filled];
    let count = here.filter(Boolean).length;
    const order: [number, number][] = [];
    while (count > 0) {
      const free = here.flatMap((_, i) => (freeAt(layout, (j) => here[j], i) ? [i] : []));
      if (free.length < 2) break;
      const a = free[Math.floor(next() * free.length)];
      const rest = free.filter((i) => i !== a);
      const b = rest[Math.floor(next() * rest.length)];
      order.push([a, b]);
      here[a] = here[b] = false;
      count -= 2;
    }
    if (count > 0) continue;
    const tiles: (Kind | null)[] = filled.map(() => null);
    const shuffledFaces = shuffled(faces, next);
    order.forEach(([a, b], k) => {
      const [fa, fb] = shuffledFaces[k];
      // Either way round, so neither face of a pair is always the one taken first.
      [tiles[a], tiles[b]] = next() < 0.5 ? [fa, fb] : [fb, fa];
    });
    return { tiles, plan: order };
  }
  return null;
}

/** Game `seed` on `layout`: it can always be cleared. */
export function deal(layout: Layout, seed: number): Board {
  const next = random(seed);
  const faces = shuffled(pairs(), next).slice(0, layout.spots.length / 2);
  const made = arrange(layout, layout.spots.map(() => true), faces, next);
  if (!made) throw new Error(`no deal found for ${layout.id} game ${seed}`);
  return { ...made, moves: 0, shuffles: 0 };
}

/** The tiles left moved to other spots among those filled, so that the board
 * can be cleared; null if no arrangement of these spots can be (two tiles left,
 * one on the other, say). `seed` picks which. */
export function shuffle(layout: Layout, board: Board, seed: number): Board | null {
  const byFamily = new Map<string, Kind[]>();
  for (const t of board.tiles) if (t !== null) byFamily.set(family(t), [...(byFamily.get(family(t)) ?? []), t]);
  // Tiles go in pairs, two by two, so every family has an even number left.
  const faces: [Kind, Kind][] = [];
  for (const kinds of byFamily.values()) for (let i = 0; i + 1 < kinds.length; i += 2) faces.push([kinds[i], kinds[i + 1]]);
  const made = arrange(layout, board.tiles.map((t) => t !== null), faces, random(seed));
  return made ? { ...board, ...made, shuffles: board.shuffles + 1 } : null;
}

/** How much taking spot `i`'s tile frees: two for each tile it lies on, one
 * for each beside it, and its layer, as high tiles hide the most. */
function weight(layout: Layout, board: Board, i: number): number {
  const { below, left, right } = links(layout);
  const here = (j: number) => board.tiles[j] !== null;
  return 2 * below[i].filter(here).length + left[i].filter(here).length + right[i].filter(here).length + layout.spots[i].z;
}

/** The pairs that can be taken now, most worth taking first, `noise` (a
 * random number between 0 and 1 per pair, for another order to try) shuffling
 * those worth about the same. */
function ranked(layout: Layout, board: Board, noise?: () => number): [number, number][] {
  const w = (p: [number, number]) => weight(layout, board, p[0]) + weight(layout, board, p[1]) + (noise ? 3 * noise() : 0);
  return available(layout, board)
    .map((p) => ({ p, w: w(p) }))
    .sort((a, b) => b.w - a.w)
    .map((x) => x.p);
}

/** Pairs that are always safe to take: all that's left of a family, when every
 * one of them is free. Taking them can't spoil any other way to clear the board. */
function safe(board: Board, free: readonly number[]): [number, number][] | null {
  const left = new Map<string, number>();
  for (const t of board.tiles) if (t !== null) left.set(family(t), (left.get(family(t)) ?? 0) + 1);
  const freeOf = new Map<string, number[]>();
  for (const i of free) {
    const f = family(board.tiles[i]!);
    freeOf.set(f, [...(freeOf.get(f) ?? []), i]);
  }
  for (const [f, spots] of freeOf) {
    if (spots.length === left.get(f) && spots.length % 2 === 0) {
      const out: [number, number][] = [];
      for (let k = 0; k < spots.length; k += 2) out.push([spots[k], spots[k + 1]]);
      return out;
    }
  }
  return null;
}

/** The pairs to take, in order, to clear `board`, if a search finds a way;
 * null if it doesn't (there may be none, or it gave up). It searches in short
 * runs of `budget` boards each, the first taking the pairs most worth taking
 * first, the rest in orders a little shuffled, as one wrong pick early on can
 * leave a long search stuck below it. */
export function solve(layout: Layout, board: Board, runs = 12, budget = 250): Pair[] | null {
  const seen = new Set<string>();
  for (let run = 0; run < runs; run++) {
    const noise = run === 0 ? undefined : random(run);
    let left = budget;
    const path: Pair[] = [];
    const go = (b: Board): boolean => {
      if (won(b)) return true;
      const key = b.tiles.map((t) => (t === null ? "0" : "1")).join("");
      // A board seen before can't be cleared (or wasn't, in this run's budget).
      if (seen.has(key) || left-- <= 0) return false;
      const forced = safe(b, freeTiles(layout, b));
      const ok = forced ? tryPairs(b, forced) : ranked(layout, b, noise).some((p) => tryPairs(b, [p]));
      if (!ok && left > 0) seen.add(key);
      return ok;
    };
    const tryPairs = (b: Board, ps: readonly Pair[]): boolean => {
      if (left <= 0) return false;
      path.push(...ps);
      if (go(ps.reduce((x, p) => ({ ...x, tiles: without(x.tiles, p[0], p[1]) }), b))) return true;
      path.length -= ps.length;
      return false;
    };
    if (go(board)) return path;
  }
  return null;
}

/** A pair to take next: the first of the board's plan, or of a way to clear it
 * a search finds, else the pair most worth taking; null if there's no pair to take. */
export function hint(layout: Layout, board: Board): Pair | null {
  return board.plan?.[0] ?? solve(layout, board)?.[0] ?? ranked(layout, board)[0] ?? null;
}
