// Captions: words over the picture for part of the video, white on a dark band near its
// bottom or its top. What each looks like is worked out here in the video's own pixels.
// The app shows it that way, scaled, over the picture, and for saving draws each on a
// canvas, exported as a see-through PNG that videod lays over the frames it's for.

import { lineWidth, ROW, wrap } from "../../../sdk/src/shapes.ts";
import type { Film } from "./pieces.ts";

export interface Caption {
  readonly id: string;
  /** Its first frame, and the one after its last. */
  readonly from: number;
  readonly to: number;
  readonly text: string;
  readonly at: "bottom" | "top";
}

export type Captions = readonly Caption[];
type Size = { readonly w: number; readonly h: number };

/** How long a new one is, in seconds, and the most there can be, and letters in one. */
const LASTS = 3;
export const MOST = 500;
export const LETTERS = 300;

/** A new one from frame `at`, up to the next there is, if that's sooner: at the bottom,
 * or the top where there's one there already. */
export function captioned(film: Film, captions: Captions, at: number, id: string): Caption {
  const from = Math.max(0, Math.min(film.frames - 1, at));
  const place = captions.some((c) => c.at === "bottom" && c.from <= from && from < c.to) ? "top" : "bottom";
  const next = Math.min(film.frames, ...captions.filter((c) => c.at === place && c.from > from).map((c) => c.from));
  return { id, from, to: Math.min(next, from + Math.round(LASTS * film.frameRate)), text: "", at: place };
}

/** How one looks on a video `size` big, in its pixels: whole and even, as video is. */
export interface Look {
  readonly x: number;
  readonly y: number;
  readonly w: number;
  readonly h: number;
  /** Its letters' size, its band's corners, and its lines. */
  readonly letters: number;
  readonly radius: number;
  readonly lines: readonly string[];
}

const even = (n: number) => 2 * Math.round(n / 2);

export function look(c: Caption, { w, h }: Size): Look {
  const letters = Math.max(12, Math.round(Math.min(w, h) / 20));
  const [side, over] = [letters * 0.7, letters * 0.3];
  const most = w * 0.86 - 2 * side;
  const lines = wrap(c.text.trim(), letters, most, true).map((l) => l.trimEnd());
  const width = Math.min(even(w * 0.96), even(Math.max(...lines.map((l) => lineWidth(l, letters, true))) + 2 * side));
  const height = Math.min(even(h), even(lines.length * letters * ROW + 2 * over));
  const gap = h * 0.06;
  return {
    x: even((w - width) / 2),
    y: Math.max(0, even(c.at === "top" ? gap : h - gap - height)),
    w: width,
    h: height,
    letters,
    radius: Math.round(letters * 0.25),
    lines,
  };
}

/** The ones that say something. */
export const said = (captions: Captions): Captions => captions.filter((c) => c.text.trim() !== "");

/** Captions as a document keeps them, and read from one: what isn't one is left out. */
export function readCaptions(data: unknown, film: Film): Captions {
  if (!Array.isArray(data)) return [];
  const frame = (n: unknown): n is number => Number.isInteger(n) && (n as number) >= 0 && (n as number) <= film.frames;
  return (data as (Partial<Caption> | null)[])
    .filter((c): c is Caption => !!c && typeof c.id === "string" && frame(c.from) && frame(c.to) && c.from < c.to && typeof c.text === "string" && (c.at === "bottom" || c.at === "top"))
    .slice(0, MOST)
    .map(({ id, from, to, text, at }) => ({ id, from, to, text: text.slice(0, LETTERS), at }));
}
