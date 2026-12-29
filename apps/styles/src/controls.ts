// Which control a value gets, and what each change of one writes. A control
// shows only values it can write back whole; any other (a side's border, a
// calc(), a mistake) is text to type.

import { cssToHex, parseCssColor } from "../../../sdk/src/csscolor.ts";
import {
  type Color, type Length, type Lookup, type Outline, parseColor, parseLengths, parseTransitions, parseValue, printLength, rgbaColor,
  type Shadow, type Transition,
} from "./values.ts";
import { type Background, type Item, readBackground, readOutlines, readShadows } from "./layers.ts";
import { resolve } from "./sheet.ts";

export type Unit = "px" | "rem";

export type Control =
  /** A colour, or null for one not chosen yet. */
  | { kind: "color"; color: Color | null }
  | { kind: "sizes"; sizes: Sizes; most: 1 | 4; negative: boolean }
  | { kind: "choice"; options: readonly string[]; value: string }
  | { kind: "font"; font: FontChoice }
  | { kind: "grain"; amount: number }
  /** An icon by its Lucide name. */
  | { kind: "icon"; name: string }
  | { kind: "background"; background: Background }
  /** A box's, which can be inset, or a text's. */
  | { kind: "shadows"; shadows: Item<Shadow>[]; of: "box" | "text" }
  | { kind: "outlines"; outlines: Item<Outline>[] }
  | { kind: "transitions"; transitions: Transition[] }
  | { kind: "text" };

/** One to four numbers as a shorthand takes them, all in one unit, or the
 * variable that's the size. */
export type Sizes = { numbers: readonly number[]; unit: Unit } | { variable: string };

/** A font by name (null: none but the fallback), and the generic one for where
 * it isn't installed. */
export interface FontChoice {
  family: string | null;
  fallback: string;
}

/** Pixels in a rem, as the compositor has it. */
const REM = 16;

const WEIGHTS = ["normal", "bold", "100", "200", "300", "400", "500", "600", "700", "800", "900"];
/** What each property that's one of a few words takes, as the menu offers them. */
const CHOICES: Record<string, { options: readonly string[]; also: RegExp }> = {
  "border-style": { options: ["solid", "none"], also: /^hidden$/ },
  "font-weight": { options: WEIGHTS, also: /^[1-8]\d\d$/ },
  "font-style": { options: ["normal", "italic"], also: /^oblique$/ },
  "background-clip": { options: ["border-box", "text"], also: /^$/ },
};
export const FALLBACKS = ["sans-serif", "serif", "monospace"];

/** The control for property `name`'s value as written. An empty one (just
 * added) gets the control that its property's values do. */
export function controlFor(name: string, value: string, lookup?: Lookup): Control {
  const text: Control = { kind: "text" };
  const choice = CHOICES[name];
  if (choice) {
    if (value === "" || choice.options.includes(value)) return { kind: "choice", options: choice.options, value };
    return choice.also.test(value) ? { kind: "choice", options: [...choice.options, value], value } : text;
  }
  if (name === "font-family") {
    const font = parseFont(value);
    return font ? { kind: "font", font } : text;
  }
  if (name === "background-grain") {
    const amount = value === "" || value === "none" ? 0 : Number(value);
    return amount >= 0 && amount <= 1 ? { kind: "grain", amount } : text;
  }
  if (name === "background") {
    const background = readBackground(value, lookup);
    return background ? { kind: "background", background } : text;
  }
  if (name === "box-shadow" || name === "text-shadow") {
    const of = name === "box-shadow" ? "box" : "text";
    const shadows = readShadows(value, lookup, of === "box");
    return shadows ? { kind: "shadows", shadows, of } : text;
  }
  if (name === "text-outline") {
    const outlines = readOutlines(value, lookup);
    return outlines ? { kind: "outlines", outlines } : text;
  }
  if (name === "transition") {
    const transitions = value === "" || value === "none" ? [] : parseTransitions(value);
    return transitions ? { kind: "transitions", transitions } : text;
  }
  // What an empty value will be, by one the property takes.
  if (value === "") {
    if (colorOf(name, "red")) return { kind: "color", color: null };
    if (parseValue(name, "1px").type !== "lengths") return text;
    return { kind: "sizes", sizes: { numbers: [], unit: "px" }, most: most(name), negative: negative(name) };
  }
  const color = colorOf(name, value, lookup);
  if (color) return { kind: "color", color };
  const v = parseValue(name, value, lookup);
  if (v.type === "lengths") {
    const sizes = parseSizes(v.lengths);
    if (sizes) return { kind: "sizes", sizes, most: most(name), negative: negative(name) };
  }
  return text;
}

/** The colour a value is. */
function colorOf(name: string, value: string, lookup?: Lookup): Color | null {
  const v = parseValue(name, value, lookup);
  return v.type === "color" ? v.color : null;
}

const most = (name: string): 1 | 4 => (parseValue(name, "1px 2px 3px 4px").type === "lengths" ? 4 : 1);
const negative = (name: string) => parseValue(name, "-1px").type === "lengths";

/** The variables that name an icon, as the compositor has them. */
const ICON_VARIABLES = new Set(["--disclosure-icon", "--disclosure-icon-open"]);

/** The control for variable `name`'s value: by what it comes to, as it may be
 * anything, but for those that are always an icon. */
export function variableControl(name: string, value: string, lookup: Lookup): Control {
  if (ICON_VARIABLES.has(name)) return { kind: "icon", name: value };
  const is = resolve(value, lookup);
  const color = parseColor(value);
  const comesTo = parseColor(is);
  if (color && comesTo && comesTo.type !== "var") return { kind: "color", color };
  const lengths = parseLengths(value, 1, true);
  const sizes = lengths && isSize(is) && parseSizes(lengths);
  return sizes ? { kind: "sizes", sizes, most: 1, negative: true } : { kind: "text" };
}

/** Lengths as a control has them, or null if it can't: in more than one unit, say. */
export function parseSizes(lengths: readonly Length[]): Sizes | null {
  const [first] = lengths;
  if (lengths.length === 1 && first?.type === "expr") {
    const name = /^var\(\s*(--[\w-]+)\s*\)$/.exec(first.text)?.[1];
    return name ? { variable: name } : null;
  }
  const numbers: number[] = [];
  const units = new Set<string>();
  for (const l of lengths) {
    if (l.type !== "number") return null;
    numbers.push(l.n);
    // (A 0 needs no unit, and goes with any.)
    if (l.unit !== "") units.add(l.unit);
  }
  return units.size > 1 ? null : { numbers, unit: units.has("rem") ? "rem" : "px" };
}

export function printSizes(s: Sizes): string {
  if ("variable" in s) return `var(${s.variable})`;
  return shortest(s.numbers).map((n) => printLength({ type: "number", n, unit: n === 0 ? "" : s.unit })).join(" ");
}

/** A shorthand's four sides (or corners), clockwise from the top (left). */
export function four(numbers: readonly number[]): [number, number, number, number] {
  const [a = 0, b = a, c = a, d = b] = numbers;
  return [a, b, c, d];
}

/** The fewest numbers that say the same. */
export function shortest(numbers: readonly number[]): number[] {
  if (numbers.length === 0) return [];
  const [a, b, c, d] = four(numbers);
  if (d !== b) return [a, b, c, d];
  if (c !== a) return [a, b, c];
  return b === a ? [a] : [a, b];
}

/** `n` of one unit in another, to a thousandth. */
export function convert(n: number, from: Unit, to: Unit): number {
  const px = from === "rem" ? n * REM : n;
  return Math.round((to === "rem" ? px / REM : px) * 1000) / 1000;
}

/** What was typed in a number field, as a number in `unit`: it may say its own
 * unit, which is then the number's. Null if it isn't one. */
export function typedSize(text: string, unit: Unit): { n: number; unit: Unit } | null {
  const m = /^([+-]?(?:\d+\.?\d*|\.\d+))\s*(px|rem)?$/i.exec(text.trim());
  return m && { n: Number(m[1]), unit: (m[2]?.toLowerCase() as Unit | undefined) ?? unit };
}

/** How tall the compositor draws a title bar whose `height` comes to `value`
 * (`Desktop::fit_title_bars`), as far as a sample needs: 28 for a `calc()`. */
export function titleBarHeight(value: string | undefined): number {
  const size = typedSize(value ?? "", "px");
  return size ? Math.min(Math.max(Math.round(convert(size.n, size.unit, "px")), 19), 120) : 28;
}

/** A `font-family` list as a font and its fallback, or null for one that names more. */
export function parseFont(value: string): FontChoice | null {
  if (value.trim() === "") return { family: null, fallback: "sans-serif" };
  if (/[()]/.test(value)) return null;
  const names = value.split(",").map((f) => f.trim().replace(/^(["'])(.*)\1$/, "$2"));
  // (What has none comes to the sans-serif one.)
  const fallback = [...FALLBACKS, "system-ui"].includes(names.at(-1)!) ? names.pop()! : "sans-serif";
  const [family = null, ...more] = names;
  return more.length > 0 || family === "" ? null : { family, fallback };
}

export function printFont(f: FontChoice): string {
  return f.family === null ? f.fallback : `"${f.family.replaceAll('"', "")}", ${f.fallback}`;
}

/** The colour a value comes to, as `#rrggbb` and the rest of its alpha (`""`
 * when opaque); null if it isn't one. */
export function shownColor(resolved: string): { rgb: string; alpha: string } | null {
  const c = parseColor(resolved);
  if (c?.type !== "literal") return null;
  const hex = rgbaColor(...c.rgba);
  const text = hex.type === "literal" ? hex.text : "";
  return { rgb: text.slice(0, 7), alpha: text.slice(7) };
}

/** A colour picked for a value that had `alpha`: it keeps it, unless nothing would
 * show. A variable, or a colour with an alpha of its own, stays as it is. */
export function withAlpha(picked: string, alpha: string): string {
  const c = parseCssColor(picked);
  if (!c || c.a !== 1 || alpha === "" || alpha === "00") return picked;
  // The modern functions take it in their own way; the rest are as good in hex.
  if (!/^[a-z]+\([^,/]*\)$/i.test(picked)) return cssToHex(picked) + alpha;
  return `${picked.slice(0, -1).trimEnd()} / ${Number(((parseInt(alpha, 16) / 255) * 100).toFixed(1))}%)`;
}

/** Whether a value, its variables followed, is one size. */
export function isSize(value: string): boolean {
  return !value.includes("var(") && parseLengths(value, 1, true) !== null;
}
