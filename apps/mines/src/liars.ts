// Liar mode: the board is split into blocks, and in each, one number is off by one.
// A lie always looks like a number that could be true: a 1 is never told as a
// blank, and no number is more than the cells round it. So a blank is always true.

import type { Topology } from "./topology.ts";

/** How many cells wide and high a block is. (At the right and bottom of a board
 * that doesn't divide into them, they're cut short.) */
export const LIAR_BLOCK = 4;

/** Make one number in each block lie, in place, and return the cells that do. A
 * block with nothing but mines and blanks has none. */
export function tellLies(topology: Topology, mines: readonly number[], numbers: number[], next: () => number): number[] {
  const { width, height } = topology;
  const liars: number[] = [];
  for (let top = 0; top < height; top += LIAR_BLOCK) {
    for (let left = 0; left < width; left += LIAR_BLOCK) {
      const [over, under]: [number[], number[]] = [[], []];
      for (let y = top; y < Math.min(top + LIAR_BLOCK, height); y++) {
        for (let x = left; x < Math.min(left + LIAR_BLOCK, width); x++) {
          const cell = y * width + x;
          const n = numbers[cell];
          if (mines[cell] > 0 || n === 0) continue;
          if (n < topology.neighbors(cell).length) over.push(cell);
          if (n > 1) under.push(cell);
        }
      }
      // One too few as often as one too many, where there's a choice: most numbers
      // are 1s, so with the cell picked first nearly every lie would be a 2.
      const down = under.length > 0 && (next() < 0.5 || over.length === 0);
      const could = down ? under : over;
      if (could.length === 0) continue;
      const cell = could[Math.floor(next() * could.length)];
      numbers[cell] += down ? -1 : 1;
      liars.push(cell);
    }
  }
  return liars;
}

/** The lines between blocks, as path data, with cells `size` px across. */
export function blockLines({ width, height }: Topology, size: number): string {
  const lines: string[] = [];
  for (let x = LIAR_BLOCK; x < width; x += LIAR_BLOCK) lines.push(`M${x * size} 0V${height * size}`);
  for (let y = LIAR_BLOCK; y < height; y += LIAR_BLOCK) lines.push(`M0 ${y * size}H${width * size}`);
  return lines.join("");
}
