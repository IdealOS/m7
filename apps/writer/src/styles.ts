// What a paragraph's style looks like, and the fonts and sizes there are.

import { intern } from "./model.ts";

/** How text looks, over its paragraph's style. Sizes are in points. */
export interface Look {
  readonly font?: string;
  readonly size?: number;
  readonly bold?: boolean;
  readonly italic?: boolean;
  readonly underline?: boolean;
  readonly strike?: boolean;
  readonly color?: string;
  readonly highlight?: string;
  /** The address it goes to (see links.ts). */
  readonly link?: string;
}

export const INK = "#1f2328";
/** The colour of a link that has none of its own. */
export const LINK_INK = "#0b57d0";
export type StyleId = "title" | "subtitle" | "h1" | "h2" | "h3" | "body" | "quote" | "code";

export interface Style {
  readonly name: string;
  readonly look: Look & { readonly font: string; readonly size: number };
  /** Space over and under it, and how tall its lines are; in points, but for `line`. */
  readonly before: number;
  readonly after: number;
  readonly line: number;
  readonly indent?: number;
  /** It stays with what's under it. */
  readonly keep?: boolean;
  /** The style of the paragraph Return starts at its end, if another. */
  readonly next?: StyleId;
}

const TEXT = "Carlito";
export const STYLES: Readonly<Record<StyleId, Style>> = {
  title: { name: "Title", look: { font: TEXT, size: 28, bold: true, color: INK }, before: 0, after: 6, line: 1, keep: true, next: "body" },
  subtitle: { name: "Subtitle", look: { font: TEXT, size: 15, color: "#59636e" }, before: 0, after: 16, line: 1, keep: true, next: "body" },
  h1: { name: "Heading 1", look: { font: TEXT, size: 20, bold: true, color: "#1a4f8b" }, before: 20, after: 6, line: 1, keep: true, next: "body" },
  h2: { name: "Heading 2", look: { font: TEXT, size: 15, bold: true, color: "#1a4f8b" }, before: 14, after: 4, line: 1, keep: true, next: "body" },
  h3: { name: "Heading 3", look: { font: TEXT, size: 12, bold: true, color: INK }, before: 10, after: 3, line: 1, keep: true, next: "body" },
  body: { name: "Body", look: { font: TEXT, size: 11.5, color: INK }, before: 0, after: 8, line: 1.1 },
  quote: { name: "Quote", look: { font: "Gelasio", size: 11.5, italic: true, color: "#59636e" }, before: 4, after: 10, line: 1.15, indent: 24 },
  code: { name: "Code", look: { font: "Liberation Mono", size: 10, color: INK }, before: 0, after: 0, line: 1.05, indent: 12 },
};
export const STYLE_IDS = Object.keys(STYLES) as StyleId[];

/** A look as it's kept over `style`: only what's unlike it. */
export function own(style: StyleId, look: Look): Look {
  const base: Look = STYLES[style].look;
  return intern(Object.fromEntries(Object.entries(look).filter(([k, v]) => v !== undefined && v !== (base[k as keyof Look] ?? (typeof v === "boolean" ? false : undefined)))) as Look);
}
/** All of how text with `look` in `style` looks. */
export function full(style: StyleId, look: Look): Style["look"] {
  return { ...STYLES[style].look, ...look };
}

export const FONTS: readonly { family: string; name: string }[] = [
  { family: "Carlito", name: "Carlito (Calibri)" },
  { family: "Caladea", name: "Caladea (Cambria)" },
  { family: "Gelasio", name: "Gelasio (Georgia)" },
  { family: "Liberation Sans", name: "Liberation Sans (Arial)" },
  { family: "Liberation Serif", name: "Liberation Serif (Times)" },
  { family: "Liberation Mono", name: "Liberation Mono (Courier)" },
  { family: "Inter Variable", name: "Inter" },
  { family: "Space Grotesk", name: "Space Grotesk" },
  { family: "Space Mono", name: "Space Mono" },
];
export const SIZES: readonly number[] = [8, 9, 10, 11, 11.5, 12, 14, 15, 16, 18, 20, 24, 28, 32, 36, 48, 60, 72];
export const LINES: readonly number[] = [1, 1.1, 1.25, 1.5, 2];

/** Px in a point. */
export const POINT = 96 / 72;
