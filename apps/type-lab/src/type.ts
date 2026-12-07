// The parts of Type Lab that are worked out rather than drawn, kept apart so
// they can be tested without the compositor.

/**
 * Text this size and above, in physical pixels, is drawn from its glyphs'
 * curves; under it, from the glyph atlas. The compositor's
 * `compositor::curves::THRESHOLD`: change both together.
 */
export const THRESHOLD = 48;

/** Whether text of `size` logical pixels is drawn from its curves at display `scale`. */
export function drawnFromCurves(size: number, scale: number): boolean {
  return size * scale >= THRESHOLD;
}

/** The size range of the sweep: across the threshold at 1x and at 2x. */
export const SWEEP = { from: 16, to: 120 };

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
  return [-2, -1, -0.5, 0, 0.5, 1, 2].map((d) => Math.round((at + d / scale) * 100) / 100);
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

/** How a size reads: `48 px`, `47.5 px`. */
export function px(size: number): string {
  return `${Number.isInteger(size) ? size : size.toFixed(1)} px`;
}
