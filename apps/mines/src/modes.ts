// The modes: what shape the board is and what a number on it means. A mode's
// sizes are the ones the New Game dialog offers, beside a custom one.

import { hexagonal, square, type Topology, torus } from "./topology.ts";

export interface Size {
  readonly id: string;
  readonly name: string;
  readonly cols: number;
  readonly rows: number;
  /** How many mines, or in Night Garden, creatures. */
  readonly mines: number;
  readonly night?: Night;
}

/** What's out in Night Garden (garden.ts). */
export interface Night {
  /** How many creatures of each level, from 1 to 8. */
  readonly counts: readonly number[];
  /** The experience it takes to reach level 2, 3 and so on. */
  readonly xp: readonly number[];
}

/** How mines pile up, in a mode where a cell may hold more than one. */
export interface Piles {
  /** The most a cell may hold. */
  readonly most: 2 | 3;
  readonly often: Often;
}
export type Often = "few" | "some" | "many";

/** Of the mined cells, the share that hold more than one mine. */
export const SHARES: Record<Often, number> = { few: 0.2, some: 0.35, many: 0.5 };

export interface Mode {
  readonly id: string;
  readonly name: string;
  /** A line on what it's like, for the New Game dialog. */
  readonly summary: string;
  readonly sizes: readonly Size[];
  /** Only its own sizes, with no custom one, and no choice of guessing or not. */
  readonly fixed?: boolean;
  /** One board a day, at its one size, in place of any size and seed. */
  readonly daily?: boolean;
  /** One number in each block of LIAR_BLOCK by LIAR_BLOCK cells is off by one
   * (liars.ts). There's no dealing without guesses, and no hint. */
  readonly lies?: boolean;
  /** For a mode whose cells may hold more than one mine: how, unless told otherwise. */
  readonly piles?: Piles;
  topology(cols: number, rows: number): Topology;
  /** The number a safe `cell` shows, with `mines[c]` mines in each cell c. */
  number(topology: Topology, mines: readonly number[], cell: number): number;
}

export const classic: Mode = {
  id: "classic",
  name: "Classic",
  summary: "A number counts the mines in the eight cells round it. Open every cell that has none.",
  sizes: [
    { id: "beginner", name: "Beginner", cols: 9, rows: 9, mines: 10 },
    { id: "intermediate", name: "Intermediate", cols: 16, rows: 16, mines: 40 },
    { id: "expert", name: "Expert", cols: 30, rows: 16, mines: 99 },
  ],
  topology: square,
  number: (topology, mines, cell) => topology.neighbors(cell).reduce((n, c) => n + mines[c], 0),
};

/** With six cells round each instead of eight, numbers run lower: the mines are
 * thicker, to leave about as few blank cells as the square game's sizes do. (Any
 * more on Expert, and a few boards in a thousand can't be dealt with no guess.) */
export const hexagons: Mode = {
  ...classic,
  id: "hexagonal",
  name: "Hexagonal",
  summary: "Six-sided cells, each with six round it, so the patterns you know from squares don't hold.",
  sizes: [
    { id: "beginner", name: "Beginner", cols: 9, rows: 9, mines: 13 },
    { id: "intermediate", name: "Intermediate", cols: 16, rows: 16, mines: 50 },
    { id: "expert", name: "Expert", cols: 30, rows: 16, mines: 115 },
  ],
  topology: hexagonal,
};

export const wrapped: Mode = {
  ...classic,
  id: "wrapped",
  name: "Wrap-around",
  summary: "The left edge meets the right, and the top the bottom, so every cell has eight round it and there are no corners to start from. Drag the board to move it round.",
  topology: torus,
};

/** More mines than the classic sizes, in about as many cells. */
export const piled: Mode = {
  ...classic,
  id: "piled",
  name: "Multi-mine",
  summary: "A cell can hold more than one mine, and a number counts them all. Flag a cell once for each.",
  sizes: [
    { id: "beginner", name: "Beginner", cols: 9, rows: 9, mines: 13 },
    { id: "intermediate", name: "Intermediate", cols: 16, rows: 16, mines: 52 },
    { id: "expert", name: "Expert", cols: 30, rows: 16, mines: 110 },
  ],
  piles: { most: 2, often: "some" },
};

/** Sizes that divide into whole blocks, with far fewer mines than classic boards: a
 * lie hides a lot. Played by exact logic, opening the likeliest cell when nothing
 * is certain, about half of Beginner boards need no guess, 4 in 10 Intermediate
 * ones and 15 in 100 Expert ones. With classic's 40 mines, every Intermediate one
 * tried needed several. */
export const liar: Mode = {
  ...classic,
  id: "liar",
  name: "Liar",
  summary: "In each outlined block, one number is a lie: one too many, or one too few. Work out which, and don't trust it. You may have to guess.",
  sizes: [
    { id: "beginner", name: "Beginner", cols: 8, rows: 8, mines: 7 },
    { id: "intermediate", name: "Intermediate", cols: 16, rows: 16, mines: 24 },
    { id: "expert", name: "Expert", cols: 32, rows: 16, mines: 50 },
  ],
  lies: true,
};

const night = (id: string, name: string, counts: readonly number[], xp: readonly number[]): Size => ({
  id,
  name,
  cols: 30,
  rows: 16,
  mines: counts.reduce((a, b) => a + b, 0),
  night: { counts, xp },
});

export const garden: Mode = {
  ...classic,
  id: "garden",
  name: "Night Garden",
  summary: "The garden is overrun with creatures, from aphids to one badger, and a number adds up the levels of those round it. Send home the ones you can handle, and grow until you can face the rest.",
  sizes: [
    night("easy", "Easy", [52, 36, 24, 17, 11, 6, 3, 1], [40, 100, 160, 215, 255, 285, 305]),
    night("normal", "Normal", [60, 42, 28, 19, 12, 7, 4, 1], [45, 115, 180, 240, 290, 325, 345]),
    night("hard", "Hard", [50, 37, 29, 22, 17, 12, 7, 1], [40, 100, 170, 240, 305, 365, 405]),
  ],
  fixed: true,
};

export const daily: Mode = {
  ...classic,
  id: "daily",
  name: "Daily",
  summary: "One board a day, the same for everyone, that needs no guess. Your first finished try is the one that counts.",
  sizes: [{ id: "daily", name: "Daily", cols: 16, rows: 16, mines: 40 }],
  fixed: true,
  daily: true,
};

export const MODES: readonly Mode[] = [classic, hexagons, wrapped, piled, liar, garden, daily];

/** What a custom size may be. */
export const LIMITS = { cols: [5, 40], rows: [5, 24] } as const;

/** The most mines a board can have: room is left for the first click to open some cells. */
export const mostMines = (cols: number, rows: number): number => cols * rows - 9;

const within = (n: number, least: number, most: number) => Math.min(most, Math.max(least, Math.round(n)));

/** A custom size as near to the one asked for as the limits allow. */
export function customSize(cols: number, rows: number, mines: number): Size {
  const c = within(cols, ...LIMITS.cols);
  const r = within(rows, ...LIMITS.rows);
  return { id: "custom", name: "Custom", cols: c, rows: r, mines: within(mines, 1, mostMines(c, r)) };
}

/** What a size is, in a few words: "16 × 16, 40 mines". */
export const sizeText = (s: Size): string => `${s.cols} × ${s.rows}, ${s.mines} ${s.night ? "creatures" : s.mines === 1 ? "mine" : "mines"}`;
