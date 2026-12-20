// What the Photos app knows about pictures, without any UI: an `Image`
// document as a photo, the library's order and its rows by month, and the
// words the info panel shows. Kept apart so it can be tested on its own.

import type { Doc } from "@idealos/sdk";
import { dateFormat, dateTimeText } from "../../../sdk/src/date.ts";
import { countText } from "../../../sdk/src/count.ts";

/** One `Image` document, as the app reads it. */
export interface Photo {
  id: string;
  /** The picture's own blob. */
  blob: string;
  /** Its thumbnail's blob: about 256 px, upright (sometimes the picture itself). */
  thumb?: string;
  /**
   * A JPEG or PNG copy to show in place of a picture nothing here decodes
   * (WebP, GIF), already upright, and its type.
   */
  display?: string;
  displayMime?: string;
  /** When it was taken, in milliseconds since the Unix epoch. */
  taken?: number;
  /** As its pixels are stored, before turning it upright. */
  width?: number;
  height?: number;
  /** EXIF's 1 to 8; 5 to 8 turn it a quarter, so it's shown on its side. */
  orientation?: number;
  /** Quarter turns clockwise it's shown turned by, 1 to 3, on top of its
   * orientation; left out when it isn't. */
  turn?: number;
  camera?: string;
  location?: { lat: number; lon: number };
  caption?: string;
  favorite?: boolean;
  /** The file it was imported from. */
  file?: string;
  /** Its picture's type, as importd read it: `image/jpeg`, `image/heic`, … */
  mime?: string;
}

/** The fields a library query needs (not the source's hash and the rest). */
export const FIELDS = ["blob", "thumb", "display", "displayType", "taken", "width", "height", "orientation", "turn", "camera", "location", "caption", "favorite", "source", "type"];

const isNum = (v: unknown): v is number => typeof v === "number" && Number.isFinite(v);
const isStr = (v: unknown): v is string => typeof v === "string";
const blobOf = (v: unknown): string | undefined => {
  const hash = (v as { $blob?: unknown } | null)?.$blob;
  return isStr(hash) && hash !== "" ? hash : undefined;
};

/** A document as a photo; null if it has no picture to show. */
export function photoOf(d: Doc): Photo | null {
  const data = d.data as Record<string, unknown>;
  const blob = blobOf(data.blob);
  if (!blob) return null;
  const p: Photo = { id: d.id, blob };
  const thumb = blobOf(data.thumb);
  if (thumb) p.thumb = thumb;
  const display = blobOf(data.display);
  if (display) {
    p.display = display;
    if (isStr(data.displayType)) p.displayMime = data.displayType;
  }
  if (isNum(data.taken)) p.taken = data.taken;
  if (isNum(data.width) && isNum(data.height)) {
    p.width = data.width;
    p.height = data.height;
  }
  if (isNum(data.orientation)) p.orientation = data.orientation;
  const turn = isNum(data.turn) ? turned(data.turn, 0) : 0;
  if (turn) p.turn = turn;
  if (isStr(data.camera)) p.camera = data.camera;
  const loc = data.location as { lat?: unknown; lon?: unknown } | null | undefined;
  if (loc && isNum(loc.lat) && isNum(loc.lon)) p.location = { lat: loc.lat, lon: loc.lon };
  if (isStr(data.caption)) p.caption = data.caption;
  if (data.favorite === true) p.favorite = true;
  if (isStr(data.type)) p.mime = data.type;
  const path = (data.source as { path?: unknown } | null | undefined)?.path;
  if (isStr(path)) p.file = path;
  return p;
}

/** Quarter turns `turn` turned `by` more (-1 is a quarter left), as 0 to 3. */
export function turned(turn: number, by: number): number {
  return (((Math.round(turn) + Math.round(by)) % 4) + 4) % 4;
}

/** The blob to draw for photo `p`: its display copy, where it has one. */
export function shownBlob(p: Photo): string {
  return p.display ?? p.blob;
}

/** Newest first; undated ones last, in the order they came. */
export function newestFirst(photos: readonly Photo[]): Photo[] {
  return photos
    .map((p, i) => [p, i] as const)
    .sort(([a, i], [b, j]) => (b.taken ?? -Infinity) - (a.taken ?? -Infinity) || i - j)
    .map(([p]) => p);
}

const two = (n: number) => String(n).padStart(2, "0");

/** Which month a photo is in, as "2024-06"; undated ones together. */
export function monthKey(taken: number | undefined): string {
  if (taken === undefined) return "undated";
  const d = new Date(taken);
  return `${d.getFullYear()}-${two(d.getMonth() + 1)}`;
}

/** A month's heading: "June 2024", or "No date". */
export function monthTitle(taken: number | undefined, locale?: string): string {
  if (taken === undefined) return "No date";
  return dateFormat(locale, { month: "long", year: "numeric" }).format(taken);
}

/** One row of the grid: up to `cols` photos of one month, from `start` in the library. */
export interface Row {
  /** The month's heading, on its first row only. */
  heading?: string;
  /** Where its first photo is in the library (newest first). */
  start: number;
  count: number;
}

/** The library (newest first) as rows of `cols`, each month starting a row of its own. */
export function rowsByMonth(photos: readonly Photo[], cols: number): Row[] {
  const n = Math.max(1, Math.floor(cols));
  const rows: Row[] = [];
  let month: string | null = null;
  photos.forEach((p, i) => {
    const key = monthKey(p.taken);
    const last = rows[rows.length - 1];
    if (key !== month) {
      month = key;
      rows.push({ heading: monthTitle(p.taken), start: i, count: 1 });
    } else if (last.count < n) {
      last.count++;
    } else {
      rows.push({ start: i, count: 1 });
    }
  });
  return rows;
}

/** An album's photos (in its order) as rows of `cols`, with no months. */
export function rowsInOrder(count: number, cols: number): Row[] {
  const n = Math.max(1, Math.floor(cols));
  const rows: Row[] = [];
  for (let start = 0; start < count; start += n) rows.push({ start, count: Math.min(n, count - start) });
  return rows;
}

/** The row holding the photo at `index`, or -1. */
export function rowOf(rows: readonly Row[], index: number): number {
  return rows.findIndex((r) => index >= r.start && index < r.start + r.count);
}

/** How many tiles of `tile` px, `gap` apart, fit in `width` past a `gutter` and padding. */
export function columnsFor(width: number, tile: number, gap: number, gutter: number, padding: number): number {
  const room = width - gutter - 2 * padding + gap;
  return Math.max(1, Math.floor(room / (tile + gap)));
}

/** `index` moved `by`, kept within `count` photos. */
export function stepped(index: number, by: number, count: number): number {
  if (count <= 0) return 0;
  return Math.min(count - 1, Math.max(0, index + by));
}

/** When it was taken, in full: "Sun, 2 Jun 2024, 18:30", or "No date". */
export function takenText(taken: number | undefined, locale?: string): string {
  if (taken === undefined) return "No date";
  return dateTimeText(taken, locale);
}

/** Megapixels to one decimal, in the app's language ("12,2" in German). */
const megapixels = (locale?: string) => new Intl.NumberFormat(locale, { minimumFractionDigits: 1, maximumFractionDigits: 1 });

/** Its size as it's shown, upright and turned: "4032 × 3024 (12.2 MP)". */
export function sizeText(p: Photo, locale?: string): string {
  if (p.width === undefined || p.height === undefined) return "Unknown";
  const sideways = p.orientation !== undefined && p.orientation >= 5 && p.orientation <= 8;
  const [w, h] = sideways !== ((p.turn ?? 0) % 2 === 1) ? [p.height, p.width] : [p.width, p.height];
  const mp = (w * h) / 1e6;
  return mp >= 1 ? `${w} × ${h} (${megapixels(locale).format(mp)} MP)` : `${w} × ${h}`;
}

/** Where it was taken: "48.8584° N, 2.2945° E". */
export function positionText(loc: { lat: number; lon: number } | undefined): string {
  if (!loc) return "Unknown";
  const deg = (v: number, pos: string, neg: string) => `${Math.abs(v).toFixed(4)}° ${v >= 0 ? pos : neg}`;
  return `${deg(loc.lat, "N", "S")}, ${deg(loc.lon, "E", "W")}`;
}

/** "1 photo", "12 photos". */
export function photoCount(n: number): string {
  return countText(n, "photo", "photos");
}

/** Picture types the clipboard (and every app that shows pictures) takes. */
const CLIP_TYPES = ["image/png", "image/jpeg", "image/gif", "image/webp"];

/**
 * Photo `p` as a clipboard item: the picture itself (by its blob), with its
 * caption as the text for targets that take only text; or null if it can't go
 * on the clipboard (a HEIC photo, which nothing here decodes, or one whose
 * size isn't known).
 */
export function clipItem(p: Photo): { text: string; image: { blob: string; mime: string; width: number; height: number } } | null {
  if (!p.width || !p.height) return null;
  // A display copy is upright, so a photo turned a quarter is copied on its side.
  if (p.display && p.displayMime) {
    const sideways = (p.orientation ?? 1) >= 5;
    const [width, height] = sideways ? [p.height, p.width] : [p.width, p.height];
    return { text: p.caption ?? "", image: { blob: p.display, mime: p.displayMime, width, height } };
  }
  if (!p.mime || !CLIP_TYPES.includes(p.mime)) return null;
  return { text: p.caption ?? "", image: { blob: p.blob, mime: p.mime, width: p.width, height: p.height } };
}
