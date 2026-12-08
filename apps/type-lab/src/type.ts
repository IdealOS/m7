// The parts of Type Lab that are worked out rather than drawn, kept apart so
// they can be tested without the compositor.

/**
 * Text this size and above, in physical pixels, is drawn from its glyphs'
 * curves; under it, from the glyph atlas. The compositor's
 * `compositor::curves::THRESHOLD`: change both together.
 */
export const THRESHOLD = 256;

/** Whether text of `size` logical pixels is drawn from its curves at display `scale`. */
export function drawnFromCurves(size: number, scale: number): boolean {
  return size * scale >= THRESHOLD;
}

/** The size range of the sweep: across the threshold at 1x and at 2x. */
export const SWEEP = { from: 96, to: 384 };

/**
 * The size `t` milliseconds into a sweep that takes `period` ms there and back,
 * eased at the ends, so it spends its time crossing the threshold slowly rather
 * than at the turns.
 */
export function sweepSize(t: number, period = 12_000): number {
  const k = (t % period) / period;
  const there = 1 - Math.abs(1 - 2 * k);
  const eased = (1 - Math.cos(Math.PI * there)) / 2;
  // Evenly in scale rather than in pixels, as zooming is.
  return SWEEP.from * (SWEEP.to / SWEEP.from) ** eased;
}

/** Sizes in a ladder round the threshold: what to compare for a jump in weight. */
export function ladder(scale: number): number[] {
  const at = THRESHOLD / scale;
  return [-1, -0.5, 0, 0.5, 1].map((d) => Math.round((at + d / scale) * 100) / 100);
}

/** The fonts to try, by the family a style class picks. */
export const FAMILIES: Record<string, string> = {
  "Inter": "inter",
  "Space Grotesk": "grotesk",
  "Space Mono": "mono",
};

const PROSE = [
  "The light over the harbour was thin and grey",
  "when she walked down to the water, past boats",
  "pulled up on the shingle for the winter, and nets",
  "hung to dry on the rails of the old customs house.",
];

/** `n` lines of prose for the stress test, each starting further into it. */
export function proseLines(n: number): string[] {
  return Array.from({ length: n }, (_, i) => PROSE[i % PROSE.length]);
}

/** How a size reads: `256 px`, `255.5 px`. */
export function px(size: number): string {
  return `${Number.isInteger(size) ? size : size.toFixed(1)} px`;
}

/** Which way text is drawn, whatever its size: the threshold, or all one way. */
export type DrawnBy = "auto" | "curves" | "atlas";

export const DRAWN_BY: Record<string, DrawnBy> = {
  [`Auto (curves from ${THRESHOLD} px)`]: "auto",
  "All from curves": "curves",
  "All from the atlas": "atlas",
};

/**
 * The `display.curve_text_from` setting's value for a way of drawing: the size
 * text is drawn from its curves at and above, in physical px, or `null` for the
 * compositor's own threshold. The atlas can't hold a glyph much over 2000 px, so
 * "atlas" stops there (larger text is still drawn from curves).
 */
export function curveFrom(by: DrawnBy): number | null {
  return by === "curves" ? 0 : by === "atlas" ? 2000 : null;
}

/** The way of drawing a `display.curve_text_from` value means. */
export function drawnBy(value: unknown): DrawnBy {
  if (typeof value !== "number") return "auto";
  return value <= 0 ? "curves" : value >= 2000 ? "atlas" : "auto";
}

/** The compositor's frames over a second, as the `screen` method gives them. */
export type Frames = { fps: number; avg_ms: number; max_ms: number };

/** How a second's frames read: `58 fps · avg 9.1 ms · max 14.0 ms`, or idle. */
export function readout(f: Frames | undefined): string {
  if (!f) return "Frame times: waiting for the compositor";
  if (f.fps === 0) return "Idle: nothing drawn in the last second";
  return `${f.fps} fps · avg ${f.avg_ms.toFixed(1)} ms · max ${f.max_ms.toFixed(1)} ms`;
}
