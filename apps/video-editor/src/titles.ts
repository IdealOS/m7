// Title cards: words on black, before, between or after the parts that are kept. Each is
// at a place in the video, where two pieces meet, and is there for a while of its own, so
// the timeline is longer by them: a place on it is a frame of the video, or some way into
// a card. What one looks like is worked out here in the video's own pixels, as captions are.

import type { CutPart } from "../../../sdk/src/protocol.ts";
import { ROW, wrap } from "../../../sdk/src/shapes.ts";
import { type Film, type Part, parts, type Pieces, split, within } from "./pieces.ts";

export interface Title {
  readonly id: string;
  /** The frame it comes before, or how many there are, for the end. */
  readonly at: number;
  /** How many frames it's there for. */
  readonly frames: number;
  readonly text: string;
  /** A smaller line under that, or "". */
  readonly more: string;
  /** As pieces have them. */
  readonly fadeIn?: number;
  readonly fadeOut?: number;
}

/** In order; those at one place too. */
export type Titles = readonly Title[];

/** How long one can be, in seconds, and is at first. */
export const LENGTHS: readonly number[] = [2, 3, 5, 8];
const LASTS = 3;
/** The most there can be, and letters in each of its lines. */
export const MOST = 100;
export const LETTERS = 120;

/** What's shown, in order, cut up by the cards between. */
export type Item = ({ readonly kind: "part"; readonly speed: number } & Readonly<Part>) | { readonly kind: "card"; readonly title: Title };

export function reel(pieces: Pieces, titles: Titles): Item[] {
  const out: Item[] = [];
  let next = 0;
  const cards = (until: number) => {
    for (; next < titles.length && titles[next]!.at <= until; next++) out.push({ kind: "card", title: titles[next]! });
  };
  for (const { from, to, speed = 1, fadeIn, fadeOut } of parts(pieces)) {
    cards(from);
    let at = from;
    while (next < titles.length && titles[next]!.at < to) {
      const cut = titles[next]!.at;
      out.push({ kind: "part", from: at, to: cut, speed, ...(at === from && fadeIn ? { fadeIn } : {}) });
      at = cut;
      cards(cut);
    }
    out.push({ kind: "part", from: at, to, speed, ...(at === from && fadeIn ? { fadeIn } : {}), ...(fadeOut ? { fadeOut } : {}) });
  }
  cards(Infinity);
  return out;
}

/** What videod is to make the video of: its parts, and which of them each card's before. */
export function plan(items: readonly Item[]): { parts: CutPart[]; cards: { before: number; title: Title }[] } {
  const [out, cards]: [CutPart[], { before: number; title: Title }[]] = [[], []];
  for (const i of items) {
    if (i.kind === "card") cards.push({ before: out.length, title: i.title });
    else out.push({ from: i.from, to: i.to, ...(i.speed === 1 ? {} : { speed: i.speed }), ...fades(i) });
  }
  return { parts: out, cards };
}

const frames = (i: Item): number => (i.kind === "card" ? i.title.frames : Math.ceil((i.to - i.from) / i.speed));

/** How many frames that is. */
export const length = (items: readonly Item[]): number => items.reduce((n, i) => n + frames(i), 0);

/** Its fades, as videod has them. */
export function fades(i: Item): { fade_in?: number; fade_out?: number } {
  const { fadeIn, fadeOut } = i.kind === "card" ? i.title : i;
  const [fade_in, fade_out] = [within(fadeIn, frames(i)), within(fadeOut, frames(i))];
  return { ...(fade_in > 0 ? { fade_in } : {}), ...(fade_out > 0 ? { fade_out } : {}) };
}

/** How much is left of the picture at a place, from 0 for black to 1: as videod will have it. */
export function level(items: readonly Item[], { frame, card }: Place): number {
  const i = items.find((o) => (o.kind === "card" ? o.title.id === card?.id : !card && o.from <= frame && frame < o.to));
  if (!i) return 1;
  const all = frames(i);
  const at = Math.max(0, Math.min(all - 1, i.kind === "card" ? card!.into : (frame - i.from) / i.speed));
  const { fade_in = 0, fade_out = 0 } = fades(i);
  const part = (from: number, over: number) => (from < over ? from / over : 1);
  return part(at, fade_in) * part(all - 1 - at, fade_out);
}

/** Where a new one goes, with the playhead at `frame`: before that, but after the last frame
 * of a part. */
export function placeFor(pieces: Pieces, frame: number): number {
  return parts(pieces).some((p) => p.to - 1 === frame && p.from < frame) ? frame + 1 : frame;
}

/** With a new one at `at`, after any there already. */
export function titled(film: Film, titles: Titles, at: number, id: string): Titles {
  const i = titles.findIndex((t) => t.at > at);
  return titles.toSpliced(i < 0 ? titles.length : i, 0, { id, at, frames: Math.round(LASTS * film.frameRate), text: "", more: "" });
}

/** Pieces that meet wherever there's a card. */
export const parted = (pieces: Pieces, titles: Titles): Pieces => titles.reduce((p, t) => split(p, t.at), pieces);

/** A place on the timeline: at `frame` of the video, or before that, `into` frames into a card. */
export interface Place {
  readonly frame: number;
  readonly card?: { readonly id: string; readonly into: number };
}

/** How long the timeline is, in frames. */
export const span = (film: Film, titles: Titles): number => titles.reduce((n, t) => n + t.frames, film.frames);

/** Where `frame` is on it; or where what comes before `frame` ends. */
export const startOf = (titles: Titles, frame: number): number => titles.reduce((n, t) => (t.at <= frame ? n + t.frames : n), frame);
export const endOf = (titles: Titles, frame: number): number => titles.reduce((n, t) => (t.at < frame ? n + t.frames : n), frame);

/** Each card, and where it is on it. */
export function spots(titles: Titles): { title: Title; from: number; to: number }[] {
  let before = 0;
  return titles.map((title) => {
    const from = title.at + before;
    before += title.frames;
    return { title, from, to: from + title.frames };
  });
}

/** Where a place is on the timeline, and the place that's there. */
export function toLine(titles: Titles, { frame, card }: Place): number {
  const spot = card && spots(titles).find((s) => s.title.id === card.id);
  return spot ? spot.from + Math.min(card.into, spot.title.frames - 1) : startOf(titles, frame);
}
export function fromLine(film: Film, titles: Titles, at: number): Place {
  let before = 0;
  const shown = (frame: number) => Math.max(0, Math.min(film.frames - 1, frame));
  for (const { title, from, to } of spots(titles)) {
    if (at < from) break;
    if (at < to) return { frame: shown(title.at), card: { id: title.id, into: at - from } };
    before += title.frames;
  }
  return { frame: shown(at - before) };
}

type Size = { readonly w: number; readonly h: number };

/** A line of words: how big, in the video's pixels, and how far down its top is. */
export interface Line {
  readonly text: string;
  readonly size: number;
  readonly y: number;
  readonly small: boolean;
}

/** How one looks on a video `size` big: its lines, in the middle of it. */
export function lines(t: Title, { w, h }: Size): Line[] {
  const side = Math.min(w, h);
  const of = (text: string, size: number, small: boolean) => (text.trim() === "" ? [] : wrap(text.trim(), size, w * 0.86, !small).map((l) => ({ text: l.trimEnd(), size, small })));
  const [big, small] = [Math.max(16, Math.round(side / 10)), Math.max(12, Math.round(side / 22))];
  const all = [...of(t.text, big, false), ...of(t.more, small, true)];
  const gap = all.some((l) => l.small) && all.some((l) => !l.small) ? small * 0.6 : 0;
  let y = (h - all.reduce((n, l) => n + l.size * ROW, gap)) / 2;
  return all.map((l, i) => {
    if (l.small && all[i - 1]?.small === false) y += gap;
    const at = y;
    y += l.size * ROW;
    return { ...l, y: at };
  });
}

/** Titles read from a document: what isn't one is left out. */
export function readTitles(data: unknown, film: Film): Titles {
  if (!Array.isArray(data)) return [];
  const whole = (n: unknown, least: number, most: number): n is number => Number.isInteger(n) && (n as number) >= least && (n as number) <= most;
  const longest = Math.ceil(LENGTHS.at(-1)! * film.frameRate);
  return (data as (Partial<Title> | null)[])
    .filter((t): t is Title => !!t && typeof t.id === "string" && whole(t.at, 0, film.frames) && whole(t.frames, 1, longest) && typeof t.text === "string" && typeof t.more === "string")
    .slice(0, MOST)
    .map(({ id, at, frames, text, more, fadeIn, fadeOut }) => ({
      id,
      at,
      frames,
      text: text.slice(0, LETTERS),
      more: more.slice(0, LETTERS),
      ...(whole(fadeIn, 1, longest) ? { fadeIn } : {}),
      ...(whole(fadeOut, 1, longest) ? { fadeOut } : {}),
    }))
    .toSorted((a, b) => a.at - b.at);
}
