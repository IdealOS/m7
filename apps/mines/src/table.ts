// Where the board goes in the window: its cells as big as fit, in the middle.
//
// A board that wraps round can be moved round under its frame: `pan` is the place
// on it, in cells, at the frame's top left. A strip outside the frame shows the
// cells that come next, which are the ones at the opposite side.

import { type Direction, MOVES, type Point, type Topology, wrap } from "./topology.ts";

const MARGIN = 16;
/** The smallest a cell gets, in logical pixels. It grows with the window. */
const LEAST = 14;
/** Up to this size a cell has the thinnest lines and gaps; past it, they grow too. */
const PLAIN = 48;

/** How wide the strip is, in cells. */
const STRIP = 1;
export const stripOf = (t: Topology): number => (t.period ? STRIP : 0);

export interface Place {
  /** The top left, of the strip if there is one. */
  readonly x: number;
  readonly y: number;
  /** A cell's size. */
  readonly cell: number;
  /** How much thicker than usual lines, gaps and corners are, to suit the cells: 1 or more. */
  readonly scale: number;
}

/** Where `topology`'s board goes in an area `width` by `height`. */
export function place(topology: Topology, area: { width: number; height: number }): Place {
  const [across, down] = [topology.width + 2 * stripOf(topology), topology.height + 2 * stripOf(topology)];
  const fit = Math.min((area.width - 2 * MARGIN) / across, (area.height - 2 * MARGIN) / down);
  const cell = Math.floor(Math.max(LEAST, fit));
  const middle = (room: number, cells: number) => Math.max(0, Math.round((room - cells * cell) / 2));
  return { x: middle(area.width, across), y: middle(area.height, down), cell, scale: Math.max(1, cell / PLAIN) };
}

/** Where a cell is drawn, in cells from the frame's top left. */
export function framed(t: Topology, pan: Point, cell: number): Point {
  const at = t.at(cell);
  return t.period ? { x: wrap(at.x - pan.x, t.period.x), y: wrap(at.y - pan.y, t.period.y) } : at;
}

/** The cell drawn at a place, in cells from the frame's top left, in it or in the strip. */
export function cellUnder(t: Topology, pan: Point, x: number, y: number): number | null {
  const strip = stripOf(t);
  if (!t.period) return t.cellAt(x, y);
  if (x < -strip || y < -strip || x >= t.width + strip || y >= t.height + strip) return null;
  return t.cellAt(wrap(x + pan.x, t.period.x), wrap(y + pan.y, t.period.y));
}

/** A cell as drawn at one place: a cell near an edge is also drawn in the strip
 * across from it, and one near a corner three times there. */
export interface Tile extends Point {
  readonly cell: number;
  readonly key: string;
}

export function tiles(t: Topology, pan: Point): { readonly inside: readonly Tile[]; readonly strip: readonly Tile[] } {
  const inside: Tile[] = [];
  const strip: Tile[] = [];
  const wide = stripOf(t);
  for (let cell = 0; cell < t.count; cell++) {
    const { x, y } = framed(t, pan, cell);
    inside.push({ cell, x, y, key: String(cell) });
    if (!t.period) continue;
    for (const i of [-1, 0, 1]) {
      for (const j of [-1, 0, 1]) {
        const at = { x: x + i * t.period.x, y: y + j * t.period.y };
        const shown = at.x >= -wide && at.y >= -wide && at.x < t.width + wide && at.y < t.height + wide;
        if ((i !== 0 || j !== 0) && shown) strip.push({ cell, ...at, key: `${cell}:${i}:${j}` });
      }
    }
  }
  return { inside, strip };
}

/** The pan once an arrow key has moved the cursor on from `cell`: a board that
 * wraps moves along when the cursor would leave the frame. */
export function follow(t: Topology, pan: Point, cell: number, dir: Direction): Point {
  if (!t.period) return pan;
  const at = framed(t, pan, cell);
  const [dx, dy] = MOVES[dir];
  const stays = at.x + dx >= 0 && at.y + dy >= 0 && at.x + dx < t.width && at.y + dy < t.height;
  return stays ? pan : { x: wrap(pan.x + dx, t.period.x), y: wrap(pan.y + dy, t.period.y) };
}
