// Palettes: sets of colours to choose from, which the colour picker offers as
// swatches (colorpicker.ts). Open Color comes with the SDK. Any more are `Palette`
// documents (schemas/Palette.json), so installing one is making a document, which
// Settings' Colours section does from a palette's text:
//
//   const read = parsePalette(text, "Brand");
//   if ("palette" in read) await db.put(PALETTE_TYPE, { ...read.palette });
//
// and an app offers them all with `colorPicker({ palettes: installedPalettes() })`,
// given {"type": "Palette", "access": ["read"]} in its manifest's permissions.

import { cssToHex, parseCssColor } from "./csscolor.ts";
import * as db from "./db.ts";
import { OPEN_COLOR } from "./open-color.ts";
import { memo, onCleanup } from "./signals.ts";

export { OPEN_COLOR };

/** The type of the documents palettes are installed as. */
export const PALETTE_TYPE = "Palette";
/** Most colours in a palette, and to a row of one. */
export const MAX_PALETTE = 1024;
const MAX_COLUMNS = 16;

export interface PaletteColor {
  /** As CSS writes it. */
  color: string;
  name?: string;
}

export interface Palette {
  name: string;
  colors: readonly PaletteColor[];
  /** How many colours to a row, for a palette whose rows mean something. */
  columns?: number;
}

/** The palettes there are: Open Color, then those installed, by name. Make it
 * inside the window's build function: it follows them until the window goes. */
export function installedPalettes(): () => readonly Palette[] {
  const docs = db.live({ type: PALETTE_TYPE });
  onCleanup(() => docs.close());
  return memo(() => {
    const more = docs().flatMap((d) => paletteOf(d.data) ?? []);
    return [OPEN_COLOR, ...more.sort((a, b) => a.name.localeCompare(b.name))];
  });
}

/** A `Palette` document's palette, less any colour that isn't one; null with none left. */
export function paletteOf(data: Readonly<Record<string, unknown>>): Palette | null {
  const colors = (Array.isArray(data.colors) ? data.colors : []).flatMap((c) => colorOf(c) ?? []);
  if (typeof data.name !== "string" || colors.length === 0) return null;
  return made(data.name, colors, data.columns);
}

/** What `parsePalette` makes of a text: a palette, or what's wrong with it. */
export type ReadPalette = { palette: Palette } | { error: string };

/**
 * A palette from its text, called `name` unless the text says. It may be:
 *
 * - colours, one or more to a line, as CSS writes them (or six hex digits), each
 *   line's with a name before a colon (`--brand: #f60;`) or after it (`#f60 Brand`);
 * - a GIMP palette (`.gpl`), which most drawing programs write;
 * - JSON: `{"name", "colors", "columns"}`, a list of colours, or colours by name, each
 *   one, a list of shades or shades by name (as Open Color and Tailwind have theirs).
 */
export function parsePalette(text: string, name = ""): ReadPalette {
  const t = text.trim();
  if (t === "") return { error: "There are no colours in it." };
  const read = /^[[{]/.test(t) ? readJson(t) : /^GIMP Palette\b/.test(t) ? readGimp(t) : readLines(t);
  if ("error" in read) return read;
  if (read.colors.length === 0) return { error: "There are no colours in it." };
  if (read.colors.length > MAX_PALETTE) return { error: `It has ${read.colors.length} colours; a palette has at most ${MAX_PALETTE}.` };
  const called = name.trim() || (read.name ?? "").trim();
  if (called === "") return { error: "It needs a name." };
  return { palette: made(called, read.colors, read.columns) };
}

interface Read {
  name?: string;
  colors: PaletteColor[];
  columns?: unknown;
}

function made(name: string, colors: PaletteColor[], columns: unknown): Palette {
  const whole = Number.isInteger(columns) && (columns as number) >= 1 && (columns as number) <= MAX_COLUMNS;
  return { name: name.slice(0, 200), colors, ...(whole ? { columns: columns as number } : {}) };
}

const named = (color: string, name: string): PaletteColor => (name === "" ? { color } : { color, name: name.slice(0, 200) });

/** A colour as a palette's text has it: CSS, or hex without its `#`. */
function colorText(s: string): string | null {
  const t = s.trim();
  if (/^[0-9a-f]{6}$/i.test(t)) return `#${t.toLowerCase()}`;
  return parseCssColor(t) ? t : null;
}

/** A colour in JSON: its text, or `{color, name}`. */
function colorOf(v: unknown, name = ""): PaletteColor | null {
  const o = typeof v === "object" && v !== null ? (v as { color?: unknown; name?: unknown }) : { color: v };
  const color = typeof o.color === "string" ? colorText(o.color) : null;
  return color === null ? null : named(color, typeof o.name === "string" ? o.name : name);
}

function readJson(text: string): Read | { error: string } {
  let v: unknown;
  try {
    v = JSON.parse(text);
  } catch (e) {
    return { error: `It isn't JSON: ${e instanceof Error ? e.message : String(e)}` };
  }
  const o = v as Record<string, unknown>;
  const whole = Array.isArray(v) ? { colors: v as unknown } : "colors" in o ? o : { colors: o };
  const colors: PaletteColor[] = [];
  const rows: number[] = [];
  const add = (value: unknown, name: string): string | null => {
    const c = colorOf(value, name);
    if (c) colors.push(c);
    return c ? null : `${name === "" ? "One of its colours" : `“${name}”`} isn't a colour: ${JSON.stringify(value)?.slice(0, 60)}`;
  };
  const list = whole.colors;
  if (typeof list !== "object" || list === null) return { error: "Its colours aren't a list." };
  for (const [key, value] of Object.entries(list)) {
    const name = Array.isArray(list) ? "" : key;
    // Shades: a list, or by name; not a colour with its name.
    const shades = typeof value === "object" && value !== null && !("color" in value) ? Object.entries(value) : null;
    if (shades) rows.push(shades.length);
    for (const [shade, c] of shades ?? [["", value]]) {
      const error = add(c, `${name} ${shade}`.trim());
      if (error) return { error };
    }
  }
  const even = rows.length > 1 && rows.every((n) => n === rows[0]) ? rows[0] : undefined;
  return { name: "name" in whole && typeof whole.name === "string" ? whole.name : undefined, colors, columns: "columns" in whole ? whole.columns : even };
}

function readGimp(text: string): Read | { error: string } {
  const out: Read = { colors: [] };
  for (const [i, line] of text.split(/\r?\n/).entries()) {
    const l = line.trim();
    if (i === 0 || l === "" || l.startsWith("#")) continue;
    const head = /^(Name|Columns):\s*(.*)$/i.exec(l);
    if (head) {
      if (head[1]!.toLowerCase() === "name") out.name = head[2]!;
      else out.columns = Number(head[2]);
      continue;
    }
    const m = /^(\d{1,3})\s+(\d{1,3})\s+(\d{1,3})(?:\s+(.*))?$/.exec(l);
    const color = m && cssToHex(`rgb(${m[1]} ${m[2]} ${m[3]})`);
    if (!color) return { error: `Line ${i + 1} isn't a colour: ${l.slice(0, 60)}` };
    const name = m![4]?.trim() ?? "";
    out.colors.push(named(color, name === "Untitled" ? "" : name));
  }
  return out;
}

function readLines(text: string): Read | { error: string } {
  const colors: PaletteColor[] = [];
  for (const [i, line] of text.split(/\r?\n/).entries()) {
    const l = line.trim().replace(/[;,]+$/, "");
    // (A comment, as CSS, .hex and Paint.NET's .txt files have them.)
    if (l === "" || l.startsWith("//") || l.startsWith("/*") || (l.startsWith(";"))) continue;
    const found = lineColors(l);
    if (!found) return { error: `Line ${i + 1} isn't a colour: ${l.slice(0, 60)}` };
    colors.push(...found);
  }
  return { colors };
}

/** A line's colours: one, named or not, or several. */
function lineColors(line: string): PaletteColor[] | null {
  const whole = colorText(line);
  if (whole !== null) return [{ color: whole }];
  const before = /^(?:--)?([^:]+?)\s*:\s*(.+)$/.exec(line);
  const value = before && colorText(before[2]!);
  if (value) return [named(value, before![1]!)];
  // Words, a function's own spaces and commas kept.
  const words = line.match(/[^\s,(]+(?:\([^)]*\))?/g) ?? [];
  const all = words.map(colorText);
  if (all.every((c) => c !== null)) return all.map((color) => ({ color }));
  const first = all[0];
  return first ? [named(first, line.slice(line.indexOf(words[0]!) + words[0]!.length).replace(/^[\s,]+/, ""))] : null;
}
