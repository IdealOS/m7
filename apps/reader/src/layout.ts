// How big the Reader draws pages: the zoom, as fitting the page's width or the
// whole page to the view or as a percentage, worked out into pixels. Apart from
// the UI so it can be tested on its own.

/** A page's size in points (1/72 inch). */
export interface Size {
  width: number;
  height: number;
}

/** Fit the widest page's width to the view, fit the biggest page whole, or a
 * percentage (`scale` 1 is 100%: a page at its printed size on a 96 dpi screen). */
export type Zoom = { fit: "width" } | { fit: "page" } | { scale: number };

/** Logical pixels per point at 100%. */
export const PX_PER_POINT = 96 / 72;
/** The zoom steps Zoom In and Zoom Out go through. */
export const STEPS = [0.25, 0.5, 0.75, 1, 1.25, 1.5, 2, 3, 4];
/** Space around and between pages. */
export const GAP = 12;
/** Room kept for the list's scroll bar. */
const SCROLL_BAR = 12;
/** The longest a page's side may be drawn, in logical pixels: twice that is a
 * surface's most on a Retina screen. */
export const MAX_SIDE = 2048;
/** The most pages on screen at once: pdfd keeps 16 of a document's pages
 * attached, and the list makes a page either side of those shown. */
export const MOST_ON_SCREEN = 10;

/** What the pages look like at a zoom. */
export interface Layout {
  /** Logical pixels per point. */
  scale: number;
  /** Every row's height: the tallest page and a gap. */
  rowHeight: number;
  /** Each page's size on screen, in logical pixels: `pages[0]` is page 1's. */
  pages: Size[];
  /** How wide the rows need to be to show the widest page whole, with its
   * gaps: wider than the view, the list scrolls sideways. */
  width: number;
}

/** The pages of sizes `sizes` drawn at `zoom` in a view `view` (logical pixels). */
export function layout(zoom: Zoom, view: Size, sizes: readonly Size[]): Layout {
  const widest = Math.max(1, ...sizes.map((s) => s.width));
  const tallest = Math.max(1, ...sizes.map((s) => s.height));
  const roomW = Math.max(40, view.width - 2 * GAP - SCROLL_BAR);
  const roomH = Math.max(40, view.height - GAP);
  const wanted =
    "scale" in zoom
      ? zoom.scale * PX_PER_POINT
      : zoom.fit === "width"
        ? roomW / widest
        : Math.min(roomW / widest, roomH / tallest);
  const most = MAX_SIDE / Math.max(widest, tallest);
  const least = Math.min(most, Math.max(0.05, (view.height / MOST_ON_SCREEN - GAP) / tallest));
  const scale = Math.min(most, Math.max(least, wanted));
  return {
    scale,
    rowHeight: Math.round(tallest * scale) + GAP,
    width: Math.round(widest * scale) + 2 * GAP + SCROLL_BAR,
    pages: sizes.map((s) => ({ width: Math.max(1, Math.round(s.width * scale)), height: Math.max(1, Math.round(s.height * scale)) })),
  };
}

/** The page the toolbar names, from 1, for the list's visible rows (from 0):
 * the first shown, but the last once it's scrolled to its end, where the page
 * before the last may still start higher up. */
export function pageShown(first: number, last: number, atEnd: boolean): number {
  return (atEnd ? last : first) + 1;
}

/** A scale as the percentage the toolbar shows. */
export function percent(scale: number): number {
  return Math.round((scale / PX_PER_POINT) * 100);
}

/** The next step in from `scale` (logical pixels per point), or the last. */
export function zoomIn(scale: number): Zoom {
  const now = scale / PX_PER_POINT;
  return { scale: STEPS.find((s) => s > now + 0.01) ?? STEPS[STEPS.length - 1] };
}

/** The next step out from `scale`, or the first. */
export function zoomOut(scale: number): Zoom {
  const now = scale / PX_PER_POINT;
  return { scale: [...STEPS].reverse().find((s) => s < now - 0.01) ?? STEPS[0] };
}

/** The page typed into the page field, if it's one of `pages`. */
export function pageTyped(text: string, pages: number): number | undefined {
  const n = Number(text.trim());
  return Number.isInteger(n) && n >= 1 && n <= pages ? n : undefined;
}
