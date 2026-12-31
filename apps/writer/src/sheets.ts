// A small picture of the sheets a document of cards is printed on: which page goes
// where, and which way up.

import { canvas, each, group, hstack, label, rect, vstack, type ExportSheet, type UiNode } from "moxonkit";
import { canHaveBacks, sheetsOf, sideName } from "./cards.ts";
import type { Card } from "./paper.ts";

/** How tall a picture of a sheet is, and its widest. */
const TALL = 190;
const WIDE = 170;

function drawing(card: Card, { w, h, places, lines = [] }: ExportSheet, pages: number): UiNode {
  const scale = Math.min(TALL / h, WIDE / w);
  const quarter = (turn = 0) => turn % 2 === 1;
  const first = places[0]!;
  const own = cardSize(places, w, h);
  const [cw, ch] = quarter(first.turn) ? [own.h, own.w] : [own.w, own.h];
  return canvas(
    { page: [w, h], w: Math.round(w * scale), h: Math.round(h * scale), class: "sheet" },
    rect({ x: 0, y: 0, w, h, color: "#ffffff" }),
    ...places.map((p) => {
      const there = p.page < pages;
      const text = canHaveBacks(card.id) ? `${p.page + 1}` : sideName(card, p.page + 1, 4);
      const size = canHaveBacks(card.id) ? Math.min(ch * 0.5, 110) : 62;
      // Turned about its middle, which is where the place's middle is.
      const [mx, my] = [p.x + own.w / 2, p.y + own.h / 2];
      return group(
        { x: mx - cw / 2, y: my - ch / 2, w: cw, h: ch, rotate: (p.turn ?? 0) * 90 },
        rect({ x: 4, y: 4, w: cw - 8, h: ch - 8, color: there ? "#e8eef7" : "#f4f4f4", border_color: "#9aa7b8", border_width: 4 }),
        label({ x: 0, y: ch / 2 - size * 0.65, w: cw, h: size * 1.3, text: there ? text : "", size, align: "center", color: "#334155" }),
      );
    }),
    ...lines.map(([x1, y1, x2, y2]) => rect({ x: Math.min(x1, x2) - 2, y: Math.min(y1, y2) - 2, w: Math.abs(x2 - x1) + 4, h: Math.abs(y2 - y1) + 4, color: "#64748b" })),
  );
}
/** The room each place takes: up to the next one, or as far from the other edge as it is
 * from its own. */
function cardSize(places: ExportSheet["places"], w: number, h: number): { w: number; h: number } {
  const size = (all: number[], most: number) => {
    const at = [...new Set(all.map((n) => Math.round(n)))].sort((a, b) => a - b);
    return at.length > 1 ? at[1]! - at[0]! : most - 2 * at[0]!;
  };
  return { w: size(places.map((p) => p.x), w), h: size(places.map((p) => p.y), h) };
}

/** The first sheet, both its sides if both are printed. */
export function sheetPicture(card: () => Card | undefined, pages: () => number): UiNode {
  return each(
    () => {
      const now = card();
      return now ? [{ card: now, pages: pages() }] : [];
    },
    (x) => JSON.stringify(x),
    (x) => {
      const { card: c, pages: n } = x();
      const both = !canHaveBacks(c.id) || c.back === true;
      const sides = sheetsOf(c, n).slice(0, both ? 2 : 1);
      return hstack(
        { gap: 16, justify: "center" },
        ...sides.map((s, i) => vstack({ gap: 4, align: "center" }, drawing(c, s, n), label({ text: sides.length < 2 ? "The sheet" : i === 0 ? "One side" : "The other side", class: "hint" }))),
      );
    },
  );
}
