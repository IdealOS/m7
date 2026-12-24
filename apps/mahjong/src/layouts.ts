// The layouts tiles are laid out in: where each tile sits, as `x` and `y` in
// half a tile's width and height (so a tile can sit half a row down from its
// neighbours) and `z`, its layer, 0 on the table. A tile covers its spot and the
// next one right and down: x to x + 2, y to y + 2. The layouts are this app's
// own: built from blocks and rows of tiles, stacked.

export interface Spot {
  readonly x: number;
  readonly y: number;
  readonly z: number;
}

export interface Layout {
  readonly id: string;
  readonly name: string;
  /** What it's like, a sentence, for the New Game dialog. */
  readonly summary: string;
  readonly spots: readonly Spot[];
}

/** `cols` by `rows` tiles on layer `z`, the top left one at (`x`, `y`). */
function block(z: number, x: number, y: number, cols: number, rows: number): Spot[] {
  const out: Spot[] = [];
  for (let j = 0; j < rows; j++) for (let i = 0; i < cols; i++) out.push({ x: x + 2 * i, y: y + 2 * j, z });
  return out;
}

/** The edge of a `cols` by `rows` block on layer `z`: its first and last rows and columns. */
function ring(z: number, x: number, y: number, cols: number, rows: number): Spot[] {
  return block(z, x, y, cols, rows).filter((s) => s.x === x || s.y === y || s.x === x + 2 * (cols - 1) || s.y === y + 2 * (rows - 1));
}

/** Rows of `widths` tiles on layer `z`, each centred on `centre` (in half tiles), from row `y` down. */
function rows(z: number, centre: number, y: number, widths: readonly number[]): Spot[] {
  return widths.flatMap((w, j) => block(z, centre - w, y + 2 * j, w, 1));
}

/** A stepped pyramid, five layers high: 144 tiles. */
const pyramid: Layout = {
  id: "pyramid",
  name: "Pyramid",
  summary: "A stepped pyramid five layers high, with a tile on each end of its middle. All 144 tiles.",
  spots: [
    ...block(0, 0, 0, 12, 6),
    { x: -2, y: 5, z: 0 },
    { x: 24, y: 5, z: 0 },
    ...block(1, 2, 2, 10, 4),
    ...block(2, 4, 4, 8, 2),
    ...block(3, 6, 4, 6, 2),
    ...block(4, 10, 5, 2, 1),
  ],
};

/** Walls round a courtyard, a tower at each corner and a keep in the middle. */
const fortress: Layout = {
  id: "fortress",
  name: "Fortress",
  summary: "High walls with a tower at each corner and a keep in the courtyard. The walls hide a lot.",
  spots: [
    ...block(0, 0, 0, 12, 8),
    ...ring(1, 0, 0, 12, 8),
    ...[[0, 0], [22, 0], [0, 14], [22, 14]].map(([x, y]) => ({ x, y, z: 2 })),
    ...block(1, 10, 6, 2, 2),
    ...block(2, 10, 7, 2, 1),
  ],
};

/** Two peaks on one long base, a bridge between them. */
const peaks: Layout = {
  id: "peaks",
  name: "Twin Peaks",
  summary: "Two peaks on a long base, joined by a bridge half a row down. Clear the bridge to reach the valley.",
  spots: [
    ...block(0, 0, 0, 14, 6),
    ...block(1, 2, 2, 4, 4),
    ...block(2, 4, 4, 2, 2),
    { x: 5, y: 5, z: 3 },
    ...block(1, 18, 2, 4, 4),
    ...block(2, 20, 4, 2, 2),
    { x: 21, y: 5, z: 3 },
    ...block(1, 10, 5, 4, 1),
  ],
};

/** A diamond, its layers smaller diamonds. */
const diamond: Layout = {
  id: "diamond",
  name: "Diamond",
  summary: "A diamond of rows that widen to the middle and narrow again, with smaller diamonds on it.",
  spots: [
    ...rows(0, 12, 0, [4, 8, 10, 12, 12, 10, 8, 4]),
    { x: -2, y: 7, z: 0 },
    { x: 24, y: 7, z: 0 },
    ...rows(1, 12, 2, [6, 8, 8, 6]),
    ...rows(2, 12, 4, [4, 4]),
    ...rows(3, 12, 5, [2]),
  ],
};

/** A small one, for a quick game. */
const steps: Layout = {
  id: "steps",
  name: "Steps",
  summary: "A short game: four low steps of 60 tiles.",
  spots: [...block(0, 0, 0, 8, 4), ...block(1, 2, 1, 6, 3), ...block(2, 4, 2, 4, 2), ...block(3, 6, 3, 2, 1)],
};

/** The layouts, in the order the New Game dialog lists them. */
export const LAYOUTS: readonly Layout[] = [pyramid, fortress, peaks, diamond, steps];
