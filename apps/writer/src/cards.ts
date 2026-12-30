// Cards and labels: a document whose pages are each a card, or a side of one, put
// together on sheets of paper only when it's printed or made a PDF. Business cards go
// beside each other; a greeting card's sides go where they'll be right once it's folded.
// Lengths are in px, 96 to an inch.

import type { ExportSheet, PagePlace, PrintSides } from "moxonkit";
import { type Card, type CardId, PAPERS, type Page } from "./paper.ts";

const inch = (n: number) => n * 96;
const mm = (n: number) => (n / 25.4) * 96;

interface Kind {
  readonly name: string;
  readonly on: "letter" | "a4";
  /** One card, or one side of a folded one. */
  readonly w: number;
  readonly h: number;
  readonly margin: number;
}
interface Repeated extends Kind {
  readonly across: number;
  readonly down: number;
  /** They lie a quarter turned on the sheet, to fit. */
  readonly turned?: boolean;
  /** Between one and the next across: none, unless the sheet comes already cut. */
  readonly gap?: number;
  /** There's room around them for marks to cut by, and a use for them. */
  readonly cut?: boolean;
}
interface Folded extends Kind {
  readonly fold: "half" | "quarter";
}

const half = (on: "letter" | "a4") => ({ on, fold: "half", w: PAPERS[on].h / 2, h: PAPERS[on].w, margin: inch(0.6) }) as const;
const quarter = (on: "letter" | "a4") => ({ on, fold: "quarter", w: PAPERS[on].w / 2, h: PAPERS[on].h / 2, margin: inch(0.5) }) as const;

export const CARDS: Readonly<Record<CardId, Repeated | Folded>> = {
  business: { name: "Business cards, 3.5 × 2 in", on: "letter", w: inch(3.5), h: inch(2), margin: inch(0.2), across: 2, down: 5, cut: true },
  half: { name: "Folded card, half a US Letter sheet", ...half("letter") },
  quarter: { name: "Folded card, a quarter of a US Letter sheet", ...quarter("letter") },
  postcard: { name: "Postcards, 5.5 × 4.25 in", on: "letter", w: inch(5.5), h: inch(4.25), margin: inch(0.4), across: 2, down: 2, turned: true },
  badge: { name: "Name badges, 4 × 3 in", on: "letter", w: inch(4), h: inch(3), margin: inch(0.3), across: 2, down: 3, cut: true },
  address: { name: "Address labels, 2⅝ × 1 in", on: "letter", w: inch(2.625), h: inch(1), margin: inch(0.12), across: 3, down: 10, gap: inch(0.125) },
  business_a4: { name: "Business cards, 85 × 55 mm", on: "a4", w: mm(85), h: mm(55), margin: mm(5), across: 2, down: 5, cut: true },
  half_a4: { name: "Folded card, half an A4 sheet", ...half("a4") },
  quarter_a4: { name: "Folded card, a quarter of an A4 sheet", ...quarter("a4") },
  postcard_a4: { name: "Postcards, A6", on: "a4", w: PAPERS.a4.h / 2, h: PAPERS.a4.w / 2, margin: mm(10), across: 2, down: 2, turned: true },
  badge_a4: { name: "Name badges, 90 × 55 mm", on: "a4", w: mm(90), h: mm(55), margin: mm(6), across: 2, down: 5, cut: true },
  address_a4: { name: "Address labels, 63.5 × 38.1 mm", on: "a4", w: mm(63.5), h: mm(38.1), margin: mm(4), across: 3, down: 7, gap: mm(2.5) },
};

/** The kinds there are, those on the paper someone here has first. */
export function kindsFor(paper: "letter" | "a4"): CardId[] {
  const all = Object.keys(CARDS) as CardId[];
  return [...all.filter((k) => CARDS[k].on === paper), ...all.filter((k) => CARDS[k].on !== paper)];
}

/** The page of a document of cards `id`. */
export function cardPage(id: CardId): Page {
  const { w, h, margin } = CARDS[id];
  return { paper: "custom", size: { w: Math.round(w), h: Math.round(h) }, margins: "custom", sides: [margin, margin, margin, margin], landscape: false, numbers: false, card: { id, ...(canMark(id) ? { marks: true } : {}) } };
}
/** Whether marks to cut by can go around them. */
export function canMark(id: CardId): boolean {
  const kind = CARDS[id];
  return "cut" in kind && kind.cut === true;
}
export const canHaveBacks = (id: CardId): boolean => !("fold" in CARDS[id]);
/** The fewest pages that `card` is whole with. */
export const pagesOf = (card: Card): number => (canHaveBacks(card.id) ? (card.back ? 2 : 1) : 4);

const SIDES = ["Front", "Inside left", "Inside right", "Back"];
/** What page `n` (from 1) of `pages` is on the card. */
export function sideName(card: Card, n: number, pages: number): string {
  if (!canHaveBacks(card.id)) return SIDES[n - 1] ?? "Not on the card, which has four sides";
  const each = card.back ? 2 : 1;
  const [i, all] = [Math.ceil(n / each), Math.ceil(pages / each)];
  const name = all > 1 ? `Card ${i} of ${all}` : "Card";
  return card.back ? `${name}, ${n % 2 ? "front" : "back"}` : name;
}

/** What it comes to, in words. */
export function cardText(card: Card): string {
  const kind = CARDS[card.id];
  const paper = PAPERS[kind.on].name;
  if ("fold" in kind) {
    return kind.fold === "half" ? `One sheet of ${paper}, printed on both sides and folded once.` : `One sheet of ${paper}, printed on one side and folded twice.`;
  }
  return `${kind.across * kind.down} to a sheet of ${paper}${card.back ? ", printed on both sides" : ""}.`;
}

/** Which sides of the paper it's printed on. A half-fold card's sheet is sideways, and
 * turned like a book's page that's over its short edge. */
export function sidesOf(card: Card): PrintSides {
  const kind = CARDS[card.id];
  if ("fold" in kind) return kind.fold === "half" ? "short" : "one";
  return card.back ? "long" : "one";
}

/** The sheets that `pages` pages of `card` are printed on. */
export function sheetsOf(card: Card, pages: number): ExportSheet[] {
  const kind = CARDS[card.id];
  const { w: W, h: H } = PAPERS[kind.on];
  if ("fold" in kind) {
    const { w, h } = kind;
    if (kind.fold === "half") {
      return [
        { w: H, h: W, places: [{ page: 3, x: 0, y: 0 }, { page: 0, x: w, y: 0 }] },
        { w: H, h: W, places: [{ page: 1, x: 0, y: 0 }, { page: 2, x: w, y: 0 }] },
      ];
    }
    // The top half goes behind, and then the left: the inside is upside down until then.
    return [{ w: W, h: H, places: [{ page: 2, x: 0, y: 0, turn: 2 }, { page: 1, x: w, y: 0, turn: 2 }, { page: 3, x: 0, y: h }, { page: 0, x: w, y: h }] }];
  }

  const { across, down, gap = 0, turned = false } = kind;
  const [w, h] = turned ? [kind.h, kind.w] : [kind.w, kind.h];
  const [x0, y0] = [(W - across * w - (across - 1) * gap) / 2, (H - down * h) / 2];
  const room = across * down;
  const each = card.back ? 2 : 1;
  const designs = Math.max(1, Math.ceil(pages / each));
  const out: ExportSheet[] = [];
  for (let first = 0; first < designs; first += room) {
    const side = (which: number): PagePlace[] =>
      Array.from({ length: room }, (_, i) => {
        const x = x0 + (i % across) * (w + gap);
        // The sheet turns over like a book's page, so what's on the left goes to the
        // right. Each card does too: one turned a quarter has its back turned the other way.
        return { page: ((first + i) % designs) * each + which, x: which ? W - x - w : x, y: y0 + Math.floor(i / across) * h, ...(turned ? { turn: which ? 3 : 1 } : {}) };
      });
    const lines = card.marks && canMark(card.id) ? marks([x0, y0], [w, h], [across, down]) : [];
    out.push({ w: W, h: H, places: side(0), ...(lines.length > 0 ? { lines } : {}) });
    if (card.back) out.push({ w: W, h: H, places: side(1) });
  }
  return out;
}

/** How long a mark to cut by is, and how far from the cards. */
const MARK = 18;
const CLEAR = 5;
function marks([x0, y0]: readonly [number, number], [w, h]: readonly [number, number], [across, down]: readonly [number, number]): [number, number, number, number][] {
  const [x1, y1] = [x0 + across * w, y0 + down * h];
  const xs = Array.from({ length: across + 1 }, (_, i) => x0 + i * w);
  const ys = Array.from({ length: down + 1 }, (_, i) => y0 + i * h);
  return [
    ...xs.flatMap((x): [number, number, number, number][] => [[x, y0 - CLEAR - MARK, x, y0 - CLEAR], [x, y1 + CLEAR, x, y1 + CLEAR + MARK]]),
    ...ys.flatMap((y): [number, number, number, number][] => [[x0 - CLEAR - MARK, y, x0 - CLEAR, y], [x1 + CLEAR, y, x1 + CLEAR + MARK, y]]),
  ];
}
