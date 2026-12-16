// Making a lot of rows without holding up the window: what's wanted is made a
// piece at a time, in order, with a pause between for presses and drawing.

import { effect, signal, untrack } from "@idealos/sdk";

/** How long to go on making pieces before a pause, in ms. (Longer ones take about
 * as long in all on a Pi 4, and the window answers less often.) */
const SLICE = 100;
/** The pause, in ms. (With none, what a slice made isn't sent until they all are.) */
const PAUSE = 8;
/** Fewer left than this are made too soon to say so. */
const FEW = 8;

export interface Pieces {
  /** Whether a piece is to be there by now. */
  made(piece: string): boolean;
  /** How much of a long wait is over, from 0 to 1; null when there's none. */
  progress(): number | null;
}

/** Make each of `wanted` in turn, the first at once. One that's no longer wanted
 * isn't made, or goes; those that still are stay. */
export function inPieces(wanted: () => readonly string[]): Pieces {
  const [made, setMade] = signal<ReadonlySet<string>>(new Set());
  const [progress, setProgress] = signal<number | null>(null);
  let next: ReturnType<typeof setTimeout> | undefined;
  // How many there were to make when this wait began.
  let total = 0;
  let round = 0;

  // The first slice is one piece, to have something there.
  const step = (slice: number) => {
    next = undefined;
    const until = Date.now() + slice;
    let left = wanted().filter((p) => !made().has(p));
    do {
      const [piece, ...rest] = left;
      if (piece === undefined) break;
      setMade((was) => new Set(was).add(piece));
      left = rest;
    } while (Date.now() < until);
    setProgress(left.length > 0 && total >= FEW ? 1 - left.length / total : null);
    if (left.length > 0) next = setTimeout(() => step(SLICE), PAUSE);
  };

  effect(() => {
    const want = new Set(wanted());
    untrack(() => {
      if (next !== undefined) clearTimeout(next);
      const kept = [...made()].filter((p) => want.has(p));
      if (kept.length < made().size) setMade(new Set(kept));
      total = want.size - kept.length;
      // Once what holds them is there too, or the first slice would be them all.
      const now = ++round;
      queueMicrotask(() => now === round && step(0));
    });
  });
  return { made: (piece) => made().has(piece), progress };
}
