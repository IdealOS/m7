// The paper a document is on: its size, which way it's turned, and its margins, kept as
// the document's `page`. Lengths are in px, 96 to an inch.

const INCH = 96;
const mm = (n: number) => Math.round((n / 25.4) * INCH);
const inch = (n: number) => n * INCH;

export type PaperId = "letter" | "a4" | "legal" | "a5" | "a3" | "tabloid" | "b5" | "card46" | "card57" | "a6" | "env10" | "dl" | "c5";
interface Size {
  readonly w: number;
  readonly h: number;
}
/** Each upright. `turned`: it starts sideways, as envelopes are written on. */
export const PAPERS: Readonly<Record<PaperId, Size & { name: string; turned?: boolean }>> = {
  letter: { name: "US Letter", w: 816, h: 1056 },
  legal: { name: "US Legal", w: 816, h: 1344 },
  tabloid: { name: "Tabloid", w: inch(11), h: inch(17) },
  a3: { name: "A3", w: mm(297), h: mm(420) },
  a4: { name: "A4", w: 794, h: 1123 },
  a5: { name: "A5", w: 559, h: 794 },
  a6: { name: "A6", w: mm(105), h: mm(148) },
  b5: { name: "B5", w: mm(176), h: mm(250) },
  card46: { name: "Photo card, 4 × 6 in", w: inch(4), h: inch(6) },
  card57: { name: "Photo card, 5 × 7 in", w: inch(5), h: inch(7) },
  env10: { name: "Envelope, US No. 10", w: inch(4.125), h: inch(9.5), turned: true },
  dl: { name: "Envelope, DL", w: mm(110), h: mm(220), turned: true },
  c5: { name: "Envelope, C5", w: mm(162), h: mm(229), turned: true },
};
export type MarginId = "narrow" | "normal" | "wide";
export const MARGINS: Readonly<Record<MarginId, { name: string; across: number; down: number }>> = {
  narrow: { name: "Narrow", across: 0.5, down: 0.5 },
  normal: { name: "Normal", across: 1, down: 1 },
  wide: { name: "Wide", across: 1.75, down: 1 },
};
/** Top, right, bottom, left. */
export type Sides = readonly [number, number, number, number];

/** The kinds of cards and labels there are (see cards.ts). */
export const CARD_IDS = ["business", "half", "quarter", "postcard", "badge", "address", "business_a4", "half_a4", "quarter_a4", "postcard_a4", "badge_a4", "address_a4"] as const;
export type CardId = (typeof CARD_IDS)[number];
/** What a document's pages are, if they're cards to put together on a sheet of paper. */
export interface Card {
  readonly id: CardId;
  /** Every second page is the back of the one before. */
  readonly back?: boolean;
  /** Marks to cut by go around them. */
  readonly marks?: boolean;
}
function readCard(v: unknown): Card | undefined {
  const c = (typeof v === "object" && v !== null ? v : {}) as Record<string, unknown>;
  const id = CARD_IDS.find((k) => k === c.id);
  return id && { id, ...(c.back === true ? { back: true } : {}), ...(c.marks === true ? { marks: true } : {}) };
}

/** How short and how long a side of paper may be. */
export const SHORTEST = 48;
export const LONGEST = 8000;
/** The most of the paper one margin may take. */
const MOST = 0.4;

/** A document's `page`. */
export interface Page {
  readonly paper: PaperId | "custom";
  /** Custom paper's size, upright. */
  readonly size?: Size;
  readonly margins: MarginId | "custom";
  readonly sides?: Sides;
  readonly landscape: boolean;
  readonly numbers: boolean;
  /** They face each other, as a book's: the left margin is the inside one. It's the whole
   * document's, and a section's own says nothing. */
  readonly facing?: boolean;
  /** It's the whole document's too. */
  readonly card?: Card;
}

const fits = (n: unknown, least: number, most: number): n is number => typeof n === "number" && n >= least && n <= most;
const known = <T extends string>(all: Readonly<Record<T, unknown>>, id: unknown): id is T => typeof id === "string" && Object.hasOwn(all, id);

export function readPage(v: unknown): Page {
  const p = (typeof v === "object" && v !== null ? v : {}) as Record<string, unknown>;
  const { w, h } = (typeof p.size === "object" && p.size !== null ? p.size : {}) as Record<string, unknown>;
  const size = p.paper === "custom" && fits(w, SHORTEST, LONGEST) && fits(h, SHORTEST, LONGEST) ? { w, h } : undefined;
  const all: readonly unknown[] = p.margins === "custom" && Array.isArray(p.sides) ? p.sides : [];
  const card = readCard(p.card);
  const sides = all.length === 4 && all.every((n) => fits(n, 0, LONGEST)) ? (all as unknown as Sides) : undefined;
  return {
    ...(size ? { paper: "custom", size } : { paper: known(PAPERS, p.paper) ? p.paper : "letter" }),
    ...(sides ? { margins: "custom", sides } : { margins: known(MARGINS, p.margins) ? p.margins : "normal" }),
    landscape: p.landscape === true,
    numbers: p.numbers !== false,
    ...(card ? { card } : p.facing === true ? { facing: true } : {}),
  };
}

/** It as the text area takes it. */
export function sheet(p: Page): { w: number; h: number; margins: [number, number, number, number]; numbers: boolean; facing: boolean } {
  const { w: across, h: down } = p.paper === "custom" ? p.size! : PAPERS[p.paper];
  const [w, h] = p.landscape ? [down, across] : [across, down];
  const m = p.margins === "custom" ? null : MARGINS[p.margins];
  const [top, right, bottom, left] = m ? [m.down * INCH, m.across * INCH, m.down * INCH, m.across * INCH] : p.sides!;
  const [x, y] = [Math.floor(w * MOST), Math.floor(h * MOST)];
  return { w, h, margins: [Math.min(top, y), Math.min(right, x), Math.min(bottom, y), Math.min(left, x)], numbers: p.numbers, facing: p.facing === true };
}
/** The room for text on it. */
export function room(p: Page): Size {
  const { w, h, margins: [t, r, b, l] } = sheet(p);
  return { w: w - l - r, h: h - t - b };
}

/** What choosing paper `to` changes. */
export function onPaper(p: Page, to: Page["paper"]): Partial<Page> {
  const turned = (id: Page["paper"]) => id !== "custom" && PAPERS[id].turned === true;
  if (to === "custom") {
    const { w, h } = sheet(p);
    return { paper: to, size: p.landscape ? { w: h, h: w } : { w, h } };
  }
  return { paper: to, size: undefined, landscape: turned(to) || (p.landscape && !turned(p.paper)) };
}
/** What making it `n` px across (`side` "w") or down, as it's shown, changes. Null if
 * it can't be. */
export function sized(p: Page, side: "w" | "h", n: number): Partial<Page> | null {
  if (!fits(n, SHORTEST, LONGEST)) return null;
  const now = sheet(p);
  const [w, h] = side === "w" ? [n, now.h] : [now.w, n];
  return { paper: "custom", size: p.landscape ? { w: h, h: w } : { w, h } };
}
/** What giving one side (0 to 3, as in `Sides`) a margin of `n` px changes. */
export function margined(p: Page, side: number, n: number): Partial<Page> | null {
  const { w, h, margins } = sheet(p);
  if (!fits(n, 0, Math.floor((side % 2 ? w : h) * MOST))) return null;
  return { margins: "custom", sides: margins.map((m, i) => (i === side ? n : m)) as unknown as Sides };
}

// --- Where you are ----------------------------------------------------------------------

/** Where letters are on US Letter paper, and where paper is measured in inches. */
const LETTER = ["US", "CA", "MX", "PR", "PH", "CL", "CO", "CR", "DO", "GT", "NI", "PA", "SV", "VE"];
const INCHES = ["US", "CA", "PR"];
export type Unit = "in" | "cm";
const region = (locale: string) => locale.split("-").slice(1).find((x) => /^[A-Z]{2}$/.test(x));

/** The paper someone there most likely has. Without a region, US Letter. */
export function usual(locale: string): Page {
  const at = region(locale);
  return readPage({ paper: at === undefined || LETTER.includes(at) ? "letter" : "a4" });
}
export function unitFor(locale: string): Unit {
  const at = region(locale);
  return at === undefined || INCHES.includes(at) ? "in" : "cm";
}

const PX: Readonly<Record<string, number>> = { in: INCH, '"': INCH, cm: INCH / 2.54, mm: INCH / 25.4, pt: INCH / 72 };
/** `n` px as a length to show in a field: `8.5in`, `21cm`. A field
 * steps a number only with its unit right after it. */
export function lengthText(n: number, unit: Unit): string {
  return `${Number((n / PX[unit]!).toFixed(unit === "in" ? 2 : 1))}${unit}`;
}
/** The px in a typed length, in `unit` unless it says. Null if it isn't one. */
export function readLength(text: string, unit: Unit): number | null {
  const m = /^\s*(\d+(?:[.,]\d*)?|[.,]\d+)\s*(in|cm|mm|pt|")?\s*$/i.exec(text);
  return m ? Math.round(Number(m[1]!.replace(",", ".")) * PX[m[2]?.toLowerCase() ?? unit]!) : null;
}
