// The layers of a background, a shadow list or an outline list, as the panel
// edits them. One that's hidden stays in the sheet, in a comment before the
// value (`box-shadow: /* off 1: 0 0 9px red */ 0 1px 2px #0003`), which the
// compositor steps over, so the sheet's text is still all there is.

import {
  type Color, type Gradient, type Length, type Lookup, type Outline, parseLayers, parseLengths, parseOutlines,
  parseShadows, printColor, printGradient, printLength, printOutlines, printShadows, rgbaColor, type Shadow,
} from "./values.ts";

export interface Item<T> {
  hidden: boolean;
  value: T;
}

/** A background: its gradients, the first on top, and the colour under them. */
export interface Background {
  gradients: Item<Gradient>[];
  color: Color | null;
}

/** Most shadows or outlines the compositor takes, and most gradients. */
export const MOST = 4;
export const MOST_GRADIENTS = 2;

const OFF = /^\s*\/\*\s*off (\d+): ([^]*?)\s*\*\//;

/** A list's items with the hidden ones in their places, or null if `read`
 * can't read one. */
function readItems<T>(text: string, read: (text: string) => T[] | null): Item<T>[] | null {
  const hidden: { at: number; value: T }[] = [];
  let rest = text;
  for (let m = OFF.exec(rest); m; m = OFF.exec(rest)) {
    const one = read(m[2]!);
    if (one?.length !== 1) return null;
    hidden.push({ at: Number(m[1]), value: one[0]! });
    rest = rest.slice(m[0].length);
  }
  const shown = rest.trim() === "" ? [] : read(rest);
  if (!shown) return null;
  const items = shown.map((value): Item<T> => ({ hidden: false, value }));
  for (const { at, value } of hidden.sort((a, b) => a.at - b.at)) items.splice(at, 0, { hidden: true, value });
  return items;
}

/** The comments for those of `items` that are hidden, to go before the value. */
function comments<T>(items: readonly Item<T>[], print: (value: T) => string): string {
  return items.map((l, i) => (l.hidden ? `/* off ${i}: ${print(l.value)} */ ` : "")).join("");
}

const shownOf = <T>(items: readonly Item<T>[]): T[] => items.filter((l) => !l.hidden).map((l) => l.value);

export function readShadows(text: string, lookup?: Lookup, inset = true): Item<Shadow>[] | null {
  return readItems(text, (t) => parseShadows(t, lookup, inset));
}

export function writeShadows(items: readonly Item<Shadow>[]): string {
  return comments(items, (s) => printShadows([s])) + printShadows(shownOf(items));
}

export function readOutlines(text: string, lookup?: Lookup): Item<Outline>[] | null {
  return readItems(text, (t) => parseOutlines(t, lookup));
}

export function writeOutlines(items: readonly Item<Outline>[]): string {
  return comments(items, (o) => printOutlines([o])) + printOutlines(shownOf(items));
}

/** A `background`, or null for one that isn't layers to list: a gradient
 * border's two, which go together, or a mistake. */
export function readBackground(text: string, lookup?: Lookup): Background | null {
  let color: Color | null = null;
  const gradients = readItems(text, (t) => {
    const layers = parseLayers(t, lookup);
    if (!layers || layers.some((l) => l.boxes.length > 0)) return null;
    color = layers.at(-1)!.color ?? color;
    return layers.flatMap((l) => (l.image && l.image !== "none" ? [l.image] : []));
  });
  return gradients && { gradients, color };
}

export function writeBackground(b: Background): string {
  const images = shownOf(b.gradients).map(printGradient).join(", ");
  const value = [images, b.color ? printColor(b.color) : ""].filter(Boolean).join(" ");
  return comments(b.gradients, printGradient) + (value || "none");
}

/** Whether another can be shown. */
export const roomFor = <T>(items: readonly Item<T>[], most: number) => shownOf(items).length < most;

/** `items` with the one at `from` at index `to`. */
export function moved<T>(items: readonly T[], from: number, to: number): T[] {
  const out = [...items];
  out.splice(to, 0, ...out.splice(from, 1));
  return out;
}

export const replaced = <T>(items: readonly T[], i: number, value: T): T[] => items.map((was, j) => (j === i ? value : was));

// What "+" offers.

const shadow = (text: string) => parseShadows(text)![0]!;
export const BOX_PRESETS: Readonly<Record<string, Shadow>> = {
  "Drop shadow": shadow("0 2px 6px #00000044"),
  Inset: shadow("inset 0 2px 4px #00000044"),
  Glow: shadow("0 0 14px 3px var(--accent)"),
  Ring: shadow("0 0 0 2px var(--accent)"),
};
export const TEXT_PRESETS: Readonly<Record<string, Shadow>> = {
  "Drop shadow": shadow("0 2px 4px #00000088"),
  Glow: shadow("0 0 10px 1px var(--accent)"),
};
export const OUTLINE_PRESETS: Readonly<Record<string, Outline>> = { Outline: parseOutlines("2px var(--accent)")![0]! };
const GRADIENT = parseLayers("linear-gradient(135deg, var(--accent), #db2777)")![0]!.image as Gradient;
export const GRADIENT_PRESETS: Readonly<Record<string, Gradient>> = {
  Linear: GRADIENT,
  Radial: { ...GRADIENT, kind: "radial", shape: "" },
  Conic: { ...GRADIENT, kind: "conic", shape: "" },
};

// Sizes and colours in a layer.

/** A size as its field shows it: a number is px. */
export function shownLength(l: Length | null): string {
  if (!l) return "0";
  return l.type === "number" && l.unit !== "rem" ? String(l.n) : printLength(l);
}

/** What was typed in a size's field, or null if it isn't a size. */
export function typedLength(text: string, negative = false): Length | null {
  const l = parseLengths(text.trim(), 1, negative)?.[0] ?? null;
  return l?.type === "number" ? { ...l, unit: l.n === 0 ? "" : l.unit || "px" } : l;
}

/** How much a written colour shows, in percent; null for a variable, which can't be told. */
export function opacity(c: Color | null): number | null {
  return c?.type === "literal" ? Math.round((c.rgba[3] / 255) * 100) : null;
}

export function withOpacity(c: Color, percent: number): Color {
  if (c.type !== "literal") return c;
  const [r, g, b] = c.rgba;
  return rgbaColor(r, g, b, Math.round((Math.min(100, Math.max(0, percent)) / 100) * 255));
}

