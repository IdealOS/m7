// The shape of a board: how many cells it has, which are next to which, and
// where each is drawn. The rules (board.ts), the keyboard and the window ask
// only this, so another shape (hexagons, a board that wraps round) is another
// Topology and nothing else. Places are in cells: a square cell is 1 by 1.

export type Direction = "left" | "right" | "up" | "down";

export interface Topology {
  /** How many cells: they're numbered from 0. */
  readonly count: number;
  /** The board's size, in cells. */
  readonly width: number;
  readonly height: number;
  /** The cells next to `cell`. */
  neighbors(cell: number): readonly number[];
  /** The top left of the 1 by 1 box `cell` is drawn in. */
  at(cell: number): { readonly x: number; readonly y: number };
  /** The cell drawn at a place, or null if none is. */
  cellAt(x: number, y: number): number | null;
  /** The cell an arrow key goes to from `cell`: itself at an edge. */
  step(cell: number, dir: Direction): number;
}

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
