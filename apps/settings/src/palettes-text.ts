// What the Colours section says and shows of a palette.

import type { Palette } from "@idealos/sdk";

/** Room for a palette's colours in the list, and the narrowest and widest of each. */
const STRIP = 320;
const THINNEST = 4;
const WIDEST = 16;

/** The colours a strip shows: all, or as many as fit, evenly from first to last. */
export function stripOf(palette: Palette): { colors: string[]; w: number } {
  const all = palette.colors.map((c) => c.color);
  const n = Math.min(all.length, Math.floor(STRIP / THINNEST));
  const colors = Array.from({ length: n }, (_, i) => all[n === 1 ? 0 : Math.round((i * (all.length - 1)) / (n - 1))]!);
  return { colors, w: Math.min(WIDEST, Math.floor(STRIP / n)) };
}

/** What a palette holds, in words. */
export function countOf(palette: Palette): string {
  const n = palette.colors.length;
  return n === 1 ? "1 colour" : `${n} colours`;
}
