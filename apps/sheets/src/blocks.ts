// Merged cells: blocks of a sheet that are as one cell, each kept by its first cell and its
// last. What's in a block is what's in its first cell. The others are still there, and
// anything in them is only out of sight.

import { type Area, holds, nameOf, placeOf, sizeOf } from "./address.ts";

export type Merged = ReadonlyMap<string, string>;
export interface Blocks {
  readonly all: readonly Area[];
  /** The one this cell is in. */
  at(row: number, col: number): Area | undefined;
}

export const sameArea = (a: Area, b: Area): boolean => a.top === b.top && a.left === b.left && a.bottom === b.bottom && a.right === b.right;
export const meets = (a: Area, b: Area): boolean => a.top <= b.bottom && a.bottom >= b.top && a.left <= b.right && a.right >= b.left;
export const inside = (a: Area, b: Area): boolean => holds(b, a.top, a.left) && holds(b, a.bottom, a.right);
/** How a block is kept. */
export const entryOf = (a: Area): readonly [string, string] => [nameOf(a.top, a.left), nameOf(a.bottom, a.right)];

function areaFrom(first: string, last: unknown): Area | null {
  const [from, to] = [placeOf(first), typeof last === "string" ? placeOf(last) : null];
  const a = from && to && { top: from.row, left: from.col, bottom: to.row, right: to.col };
  return a && a.bottom >= a.top && a.right >= a.left && sizeOf(a) > 1 ? a : null;
}

const NO_BLOCKS: Blocks = { all: [], at: () => undefined };
export function blocksOf(merged: Merged): Blocks {
  if (!merged.size) return NO_BLOCKS;
  const all = [...merged].flatMap(([first, last]) => areaFrom(first, last) ?? []);
  const rows = new Map<number, Area[]>();
  for (const a of all) {
    for (let r = a.top; r <= a.bottom; r++) {
      const there = rows.get(r);
      if (there) there.push(a);
      else rows.set(r, [a]);
    }
  }
  return { all, at: (row, col) => rows.get(row)?.find((a) => col >= a.left && col <= a.right) };
}
/** Those of `saved` that can be. No two share a cell, though two devices can each have
 * made one: every device then keeps the same of them. */
export function readMerged(saved: Readonly<Record<string, unknown>>): Map<string, string> {
  const all = Object.entries(saved).flatMap(([first, last]) => areaFrom(first, last) ?? []);
  all.sort((a, b) => a.top - b.top || a.left - b.left);
  const out = new Map<string, string>();
  let near: Area[] = [];
  for (const a of all) {
    near = near.filter((b) => b.bottom >= a.top);
    if (near.some((b) => meets(a, b))) continue;
    near.push(a);
    out.set(...entryOf(a));
  }
  return out;
}

/** `a`, and all of each block that some of is in it. */
export function whole(blocks: Blocks, a: Area): Area {
  let out = a;
  for (let grew = blocks.all.length > 0; grew; ) {
    grew = false;
    for (const b of blocks.all) {
      if (!meets(b, out) || inside(b, out)) continue;
      out = { top: Math.min(out.top, b.top), left: Math.min(out.left, b.left), bottom: Math.max(out.bottom, b.bottom), right: Math.max(out.right, b.right) };
      grew = true;
    }
  }
  return out;
}
