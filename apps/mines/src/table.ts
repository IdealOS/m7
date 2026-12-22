// Where the board goes in the window: its cells as big as fit, in the middle.

import type { Topology } from "./topology.ts";

const MARGIN = 16;
/** The biggest and smallest a cell gets, in logical pixels. */
const MOST = 48;
const LEAST = 14;

export interface Place {
  readonly x: number;
  readonly y: number;
  /** A cell's size. */
  readonly cell: number;
}

/** Where `topology`'s board goes in an area `width` by `height`. */
export function place(topology: Topology, area: { width: number; height: number }): Place {
  const fit = Math.min((area.width - 2 * MARGIN) / topology.width, (area.height - 2 * MARGIN) / topology.height);
  const cell = Math.floor(Math.max(LEAST, Math.min(MOST, fit)));
  const middle = (room: number, cells: number) => Math.max(0, Math.round((room - cells * cell) / 2));
  return { x: middle(area.width, topology.width), y: middle(area.height, topology.height), cell };
}
