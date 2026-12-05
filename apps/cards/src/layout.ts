// Where everything goes on the table: each pile's place and each card's, sized
// to fit the table's width (and height), with tableau piles fanned down and
// squeezed when they'd run off the bottom.

import type { Card } from "./cards.ts";
import type { Place, State } from "./game.ts";
import type { Selection } from "./session.ts";

/** Cards are 7 wide by 10 tall, near a real card's 63 by 88 mm. */
export const ASPECT = 1.4;
const MARGIN = 16;
/** Space between columns and rows, as a share of a card's width. */
const GAP = 0.14;
/** The biggest a card gets, in logical pixels. */
const MOST = 110;

export interface CardSpot {
  readonly card: Card;
  /** Its pile, and its place in it from the bottom. */
  readonly pile: number;
  readonly index: number;
  readonly x: number;
  readonly y: number;
  readonly up: boolean;
}

export interface PileSpot {
  readonly pile: number;
  readonly x: number;
  readonly y: number;
  /** Whether its place is outlined (see `Place.slot`). */
  readonly slot: boolean;
}

export interface Table {
  /** A card's size. */
  readonly w: number;
  readonly h: number;
  readonly piles: readonly PileSpot[];
  /** Every card, bottom to top in drawing order. */
  readonly cards: readonly CardSpot[];
  /** The selected cards' outline, if any. */
  readonly highlight: Box | null;
  /** The keyboard cursor's outline, just outside the selection's, if shown. */
  readonly cursor: Box | null;
}

export interface Box {
  readonly x: number;
  readonly y: number;
  readonly w: number;
  readonly h: number;
}

/** A card's width for a table `width` by `height` with `columns` columns, `rows`
 * card heights tall (by default the top row and a tableau about two cards deep). */
export function cardWidth(columns: number, width: number, height: number, rows = 3): number {
  const byWidth = (width - 2 * MARGIN) / (columns + GAP * (columns - 1));
  const byHeight = (height - 2 * MARGIN) / (ASPECT * rows + GAP);
  return Math.max(24, Math.floor(Math.min(byWidth, byHeight, MOST)));
}

export function layout(
  state: State,
  places: readonly Place[],
  columns: number,
  size: { width: number; height: number },
  selected: Selection | null,
  moved: readonly string[],
  rows = 3,
  cursorAt: Selection | null = null,
): Table {
  const w = cardWidth(columns, size.width, size.height, rows);
  const h = Math.round(w * ASPECT);
  const gap = Math.round(w * GAP);
  // Centre the grid across the table.
  const left = Math.round((size.width - (columns * w + (columns - 1) * gap)) / 2);
  const piles: PileSpot[] = [];
  const spots: CardSpot[] = [];
  let highlight: Box | null = null;
  let cursor: Box | null = null;

  state.piles.forEach((pile, i) => {
    const place = places[i];
    const x = left + Math.round(place.column * (w + gap));
    const y = MARGIN + Math.round(place.row * (h + gap));
    piles.push({ pile: i, x, y, slot: place.slot ?? true });
    const n = pile.cards.length;
    if (cursorAt?.pile === i && n === 0) cursor = { x: x - 6, y: y - 6, w: w + 12, h: h + 12 };
    // Fanned piles: face-down cards show a sliver, face-up ones their index;
    // both shrink together if the pile would pass the bottom.
    let downStep = 0;
    let upStep = 0;
    if (place.fan === "down") {
      downStep = h * 0.1;
      upStep = h * 0.26;
      const downs = pile.cards.filter((c) => !c.up).length;
      const ups = Math.max(0, n - downs - 1);
      const room = size.height - MARGIN - y - h;
      const need = downs * downStep + ups * upStep;
      if (need > room && need > 0) {
        const k = Math.max(room, 0) / need;
        downStep *= k;
        upStep *= k;
      }
    }
    const spread = place.fan === "right" ? (place.spread ?? 3) : 0;
    let dy = 0;
    const first = spots.length;
    pile.cards.forEach((c, j) => {
      let cx = x;
      if (spread > 0) {
        // The top few are fanned right; the rest are under the first of them.
        const k = j - Math.max(0, n - spread);
        if (k > 0) cx = x + Math.round(k * w * 0.24);
      }
      const spot = { card: c.card, pile: i, index: j, x: cx, y: Math.round(y + dy), up: c.up };
      spots.push(spot);
      if (place.fan === "down") dy += c.up ? upStep : downStep;
    });
    // Outlines go round card `j` and the cards on it, `out` pixels outside them.
    const around = (j: number, out: number): Box => {
      const from = spots[first + j];
      const bottom = spots[first + n - 1].y + h;
      return { x: from.x - out, y: from.y - out, w: w + 2 * out, h: bottom - from.y + 2 * out };
    };
    if (selected?.pile === i && selected.index < n) highlight = around(selected.index, 3);
    if (cursorAt?.pile === i && cursorAt.index < n) cursor = around(cursorAt.index, 6);
  });

  // Cards that just moved are drawn last, so they pass over the others.
  const last = new Set(moved);
  const cards = [...spots.filter((s) => !last.has(s.card.id)), ...spots.filter((s) => last.has(s.card.id))];
  return { w, h, piles, cards, highlight, cursor };
}
