// How much the magnifier enlarges: whole numbers, so every pixel is the same size.

export const ZOOMS: readonly number[] = [2, 3, 4, 6, 8, 12, 16, 24, 32];
export const DEFAULT_ZOOM = 8;

/** The next step up from `zoom` (`by` 1) or down (-1); the same at either end. */
export function step(zoom: number, by: 1 | -1): number {
  const next = by > 0 ? ZOOMS.find((z) => z > zoom) : ZOOMS.findLast((z) => z < zoom);
  return next ?? zoom;
}

/** The zoom a window kept, if it's one there is. */
export function keptZoom(kept: unknown): number {
  return typeof kept === "number" && ZOOMS.includes(kept) ? kept : DEFAULT_ZOOM;
}
