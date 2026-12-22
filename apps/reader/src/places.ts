// Where each document was left: its page and zoom, kept for the most recently
// read documents in one Setting (`reader.places`), so reading never writes to
// the Document itself. This is the checking and trimming of that value; store.ts
// reads and writes it.

import type { Zoom } from "./layout.ts";

/** The Setting key the Reader keeps (its manifest lets it write only this). */
export const PLACES_KEY = "reader.places";
/** The most documents whose places are kept: the longest unread are let go. */
export const MAX_PLACES = 200;

export interface Place {
  /** From 1. */
  page: number;
  zoom: Zoom;
}

/** A zoom from a stored value, if it's a sensible one. */
export function zoomFrom(v: unknown): Zoom | undefined {
  if (typeof v !== "object" || v === null) return undefined;
  const { fit, scale } = v as { fit?: unknown; scale?: unknown };
  if (fit === "width" || fit === "page") return { fit };
  if (typeof scale === "number" && Number.isFinite(scale) && scale >= 0.1 && scale <= 8) return { scale };
  return undefined;
}

/** The document a window was showing before a restart, from what it kept. */
export function docKept(v: unknown): string | undefined {
  const doc = (v as { doc?: unknown } | null | undefined)?.doc;
  return typeof doc === "string" && doc !== "" && doc.length <= 64 ? doc : undefined;
}

/** Places by document id, from a stored value: malformed ones left out, and
 * only the latest `MAX_PLACES`. */
export function placesFrom(v: unknown): Record<string, Place> {
  if (typeof v !== "object" || v === null || Array.isArray(v)) return {};
  const out: Record<string, Place> = {};
  for (const [doc, p] of Object.entries(v).slice(-MAX_PLACES)) {
    const { page, zoom } = (p ?? {}) as { page?: unknown; zoom?: unknown };
    const z = zoomFrom(zoom);
    if (doc.length <= 64 && Number.isInteger(page) && (page as number) >= 1 && z) out[doc] = { page: page as number, zoom: z };
  }
  return out;
}

/** `places` with `doc` left at `place`: the latest goes last, and only the
 * latest `MAX_PLACES` are kept. */
export function withPlace(places: Record<string, Place>, doc: string, place: Place): Record<string, Place> {
  const rest = Object.entries(places).filter(([d]) => d !== doc);
  return Object.fromEntries([...rest, [doc, place] as const].slice(-MAX_PLACES));
}
