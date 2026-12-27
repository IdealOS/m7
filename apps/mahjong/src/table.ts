// Where everything goes on the table: each tile's place, sized so the whole
// layout fits the table. A tile's picture is its face and, below and to the
// right, its side; each layer up sits one side's width up and to the left, so
// the stack shows its height. Tiles are drawn layer by layer, left to right,
// so each covers the sides of those it lies on or beside.

import type { Board, Pair } from "./board.ts";
import { isFree } from "./board.ts";
import type { Layout } from "./layouts.ts";
import type { Kind } from "./tiles.ts";

/** A tile's proportions, in the units its picture is drawn in: the face, and the side's width. */
export const FACE_W = 144;
export const FACE_H = 192;
export const SIDE = 17;

const MARGIN = 18;
/** The smallest a tile's face gets across, in logical pixels. It grows with the window. */
const LEAST = 16;

export interface TileSpot {
  readonly spot: number;
  readonly kind: Kind;
  readonly x: number;
  readonly y: number;
  readonly free: boolean;
}

export interface Box {
  readonly x: number;
  readonly y: number;
  readonly w: number;
  readonly h: number;
}

export interface Table {
  /** A tile's face, and its picture with the side. */
  readonly w: number;
  readonly h: number;
  readonly imageW: number;
  readonly imageH: number;
  /** How thick outlines are, in proportion to the tiles. */
  readonly line: number;
  /** Every tile on the table, bottom to top in drawing order. */
  readonly tiles: readonly TileSpot[];
  /** Outlines round the selected tile, the hinted pair and the keyboard's cursor. */
  readonly selected: Box | null;
  readonly hint: readonly Box[];
  readonly cursor: Box | null;
  /** The tile under the pointer, if it's free to take. */
  readonly hovered: Box | null;
}

/** The layout's extent: its spots' least x and y, and how many tiles across and down, and layers. */
function extent(layout: Layout) {
  const xs = layout.spots.map((s) => s.x);
  const ys = layout.spots.map((s) => s.y);
  const minX = Math.min(...xs);
  const minY = Math.min(...ys);
  return {
    minX,
    minY,
    across: (Math.max(...xs) + 2 - minX) / 2,
    down: (Math.max(...ys) + 2 - minY) / 2,
    layers: Math.max(...layout.spots.map((s) => s.z)) + 1,
  };
}

/** A tile face's width for `layout` on a table `width` by `height`: as big as fits both ways. */
export function tileWidth(layout: Layout, width: number, height: number): number {
  const e = extent(layout);
  const side = SIDE / FACE_W;
  const byWidth = (width - 2 * MARGIN) / (e.across + e.layers * side);
  const byHeight = (height - 2 * MARGIN) / ((e.down * FACE_H) / FACE_W + e.layers * side);
  return Math.max(LEAST, Math.min(byWidth, byHeight));
}

export function layOut(
  layout: Layout,
  board: Board,
  size: { width: number; height: number },
  selected: number | null = null,
  hint: Pair | null = null,
  cursor: number | null = null,
  hovered: number | null = null,
): Table {
  const e = extent(layout);
  const w = tileWidth(layout, size.width, size.height);
  const h = (w * FACE_H) / FACE_W;
  const d = (w * SIDE) / FACE_W;
  const line = Math.max(3, Math.round(w * 0.04));
  const totalW = e.across * w + e.layers * d;
  const totalH = e.down * h + e.layers * d;
  // Centred, leaving room up and left for the layers' rise.
  const left = (size.width - totalW) / 2 + (e.layers - 1) * d;
  const top = (size.height - totalH) / 2 + (e.layers - 1) * d;
  const at = (spot: number) => {
    const s = layout.spots[spot];
    return { x: Math.round(left + ((s.x - e.minX) / 2) * w - s.z * d), y: Math.round(top + ((s.y - e.minY) / 2) * h - s.z * d) };
  };
  const order = layout.spots
    .map((s, spot) => ({ s, spot }))
    .filter(({ spot }) => board.tiles[spot] !== null)
    .sort((a, b) => a.s.z - b.s.z || a.s.x - b.s.x || a.s.y - b.s.y);
  const tiles = order.map(({ spot }) => ({ spot, kind: board.tiles[spot]!, ...at(spot), free: isFree(layout, board, spot) }));
  const box = (spot: number | null, out: number): Box | null => {
    if (spot === null || board.tiles[spot] == null) return null;
    const p = at(spot);
    return { x: p.x - out, y: p.y - out, w: Math.round(w) + 2 * out, h: Math.round(h) + 2 * out };
  };
  return {
    w: Math.round(w),
    h: Math.round(h),
    imageW: Math.round(w + d),
    imageH: Math.round(h + d),
    line,
    tiles,
    selected: box(selected, 0),
    hint: (hint ?? []).flatMap((spot) => box(spot, 0) ?? []),
    // A pixel clear of the other outlines, so both show.
    cursor: box(cursor, line + 1),
    hovered: box(hovered !== null && board.tiles[hovered] != null && isFree(layout, board, hovered) ? hovered : null, 0),
  };
}

/** SVG path data for a rounded rectangle the size of `box`, from its top left,
 * inset by half a stroke `width` so the stroke stays inside it. */
export function roundedBox(box: Box | null | undefined, radius: number, width: number): string {
  if (!box) return "";
  const i = width / 2;
  const [w, h] = [box.w - width, box.h - width];
  const r = Math.max(0, Math.min(radius, w / 2, h / 2));
  return (
    `M${i + r} ${i}H${i + w - r}A${r} ${r} 0 0 1 ${i + w} ${i + r}V${i + h - r}A${r} ${r} 0 0 1 ${i + w - r} ${i + h}` +
    `H${i + r}A${r} ${r} 0 0 1 ${i} ${i + h - r}V${i + r}A${r} ${r} 0 0 1 ${i + r} ${i}Z`
  );
}
