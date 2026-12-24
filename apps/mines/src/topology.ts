// The shape of a board: how many cells it has, which are next to which, and
// where each is drawn. The rules (board.ts), the keyboard and the window ask
// only this, so another shape is another Topology and nothing else. Places are
// in cells: a cell is 1 across.

export type Direction = "left" | "right" | "up" | "down";

export interface Point {
  readonly x: number;
  readonly y: number;
}

/** What a cell looks like: the box it's drawn in, and its corners in that box,
 * or null for a square that fills it. */
export interface Shape {
  readonly w: number;
  readonly h: number;
  readonly corners: readonly Point[] | null;
}

export interface Topology {
  /** How many cells: they're numbered from 0. */
  readonly count: number;
  /** The board's size, in cells. */
  readonly width: number;
  readonly height: number;
  readonly shape: Shape;
  /** How far on, across and down, the board comes round to itself; null for one with edges. */
  readonly period: Point | null;
  /** The cells next to `cell`. */
  neighbors(cell: number): readonly number[];
  /** The top left of the box `cell` is drawn in. */
  at(cell: number): Point;
  /** The cell drawn at a place, or null if none is. */
  cellAt(x: number, y: number): number | null;
  /** The cell an arrow key goes to from `cell`: itself at an edge. */
  step(cell: number, dir: Direction): number;
}

/** `n` brought round into 0 up to `size`. */
export const wrap = (n: number, size: number): number => ((n % size) + size) % size;

/** Which way each arrow goes, across and down. */
export const MOVES: Record<Direction, readonly [dx: number, dy: number]> = { left: [-1, 0], right: [1, 0], up: [0, -1], down: [0, 1] };

/** A grid of squares, each next to the eight round it. */
export function square(cols: number, rows: number): Topology {
  const count = cols * rows;
  const neighbors = Array.from({ length: count }, (_, cell) => {
    const [cx, cy] = [cell % cols, Math.floor(cell / cols)];
    const out: number[] = [];
    for (let y = Math.max(0, cy - 1); y <= Math.min(rows - 1, cy + 1); y++) {
      for (let x = Math.max(0, cx - 1); x <= Math.min(cols - 1, cx + 1); x++) {
        if (x !== cx || y !== cy) out.push(y * cols + x);
      }
    }
    return out;
  });
  return {
    count,
    width: cols,
    height: rows,
    shape: { w: 1, h: 1, corners: null },
    period: null,
    neighbors: (cell) => neighbors[cell],
    at: (cell) => ({ x: cell % cols, y: Math.floor(cell / cols) }),
    cellAt(x, y) {
      const [cx, cy] = [Math.floor(x), Math.floor(y)];
      return cx >= 0 && cy >= 0 && cx < cols && cy < rows ? cy * cols + cx : null;
    },
    step(cell, dir) {
      const [x, y] = [cell % cols, Math.floor(cell / cols)];
      if (dir === "left") return x > 0 ? cell - 1 : cell;
      if (dir === "right") return x < cols - 1 ? cell + 1 : cell;
      if (dir === "up") return y > 0 ? cell - cols : cell;
      return y < rows - 1 ? cell + cols : cell;
    },
  };
}

/** A grid of squares whose left edge meets its right, and its top its bottom, so
 * every cell is next to eight. (At least 3 by 3, or a cell would meet another twice.) */
export function torus(cols: number, rows: number): Topology {
  const flat = square(cols, rows);
  const cellOf = (x: number, y: number) => wrap(y, rows) * cols + wrap(x, cols);
  const beside = (cell: number, dx: number, dy: number) => cellOf((cell % cols) + dx, Math.floor(cell / cols) + dy);
  const neighbors = Array.from({ length: flat.count }, (_, cell) =>
    [-1, 0, 1].flatMap((dy) => [-1, 0, 1].filter((dx) => dx !== 0 || dy !== 0).map((dx) => beside(cell, dx, dy))),
  );
  return {
    ...flat,
    period: { x: cols, y: rows },
    neighbors: (cell) => neighbors[cell],
    step: (cell, dir) => beside(cell, ...MOVES[dir]),
  };
}

/** A hexagon 1 across, standing on a corner: its height, and how far down the
 * next row is (each row sits in the notches of the one above). */
const HEX_HEIGHT = 2 / Math.sqrt(3);
const HEX_ROW = Math.sqrt(3) / 2;
const HEXAGON: Shape = {
  w: 1,
  h: HEX_HEIGHT,
  corners: [
    { x: 0.5, y: 0 },
    { x: 1, y: HEX_HEIGHT / 4 },
    { x: 1, y: (3 * HEX_HEIGHT) / 4 },
    { x: 0.5, y: HEX_HEIGHT },
    { x: 0, y: (3 * HEX_HEIGHT) / 4 },
    { x: 0, y: HEX_HEIGHT / 4 },
  ],
};

/** A grid of hexagons, each next to the six round it. Every second row is half a
 * cell to the right, so the board is close to a rectangle. */
export function hexagonal(cols: number, rows: number): Topology {
  const count = cols * rows;
  const shift = (row: number) => (row % 2 === 0 ? 0 : 0.5);
  const on = (col: number, row: number) => col >= 0 && row >= 0 && col < cols && row < rows;
  const neighbors = Array.from({ length: count }, (_, cell) => {
    const [col, row] = [cell % cols, Math.floor(cell / cols)];
    // The two it touches in the row above, and in the one below, start here.
    const left = row % 2 === 0 ? col - 1 : col;
    const round = [[left, row - 1], [left + 1, row - 1], [col - 1, row], [col + 1, row], [left, row + 1], [left + 1, row + 1]];
    return round.filter(([c, r]) => on(c, r)).map(([c, r]) => r * cols + c);
  });
  return {
    count,
    width: cols + 0.5,
    height: (rows - 1) * HEX_ROW + HEX_HEIGHT,
    shape: HEXAGON,
    period: null,
    neighbors: (cell) => neighbors[cell],
    at(cell) {
      const row = Math.floor(cell / cols);
      return { x: (cell % cols) + shift(row), y: row * HEX_ROW };
    },
    cellAt(x, y) {
      // A place is in the hexagon whose middle is nearest, of a grid without end.
      const near = Math.round((y - HEX_HEIGHT / 2) / HEX_ROW);
      let best = { col: 0, row: 0, far: Infinity };
      for (let row = near - 1; row <= near + 1; row++) {
        const s = shift(Math.abs(row));
        const col = Math.round(x - 0.5 - s);
        const far = (col + s + 0.5 - x) ** 2 + (row * HEX_ROW + HEX_HEIGHT / 2 - y) ** 2;
        if (far < best.far) best = { col, row, far };
      }
      return on(best.col, best.row) ? best.row * cols + best.col : null;
    },
    // Up and down keep to the column, which zigzags: right, then left.
    step(cell, dir) {
      const [col, row] = [cell % cols, Math.floor(cell / cols)];
      const [c, r] = { left: [col - 1, row], right: [col + 1, row], up: [col, row - 1], down: [col, row + 1] }[dir];
      return on(c, r) ? r * cols + c : cell;
    },
  };
}
