// The Input section's scroll speed, apart from the widgets so it can be tested:
// the `input.scroll_speed` setting the compositor follows, a multiple of the
// wheel's usual step (crates/compositor/src/input.rs keeps it within the same
// bounds).

/** The least and the most the scroll wheel's speed may be. */
export const SCROLL_SPEED_MIN = 0.25;
export const SCROLL_SPEED_MAX = 4;

/** The speed a setting's value asks for, as the compositor reads it: 1 without a number. */
export function scrollSpeed(value: unknown): number {
  if (typeof value !== "number" || !Number.isFinite(value)) return 1;
  return Math.min(SCROLL_SPEED_MAX, Math.max(SCROLL_SPEED_MIN, value));
}

/** `1×`, `2.5×`, `0.25×`: the speed, as the slider's label. */
export function speedLabel(speed: number): string {
  return `${Number(speed.toFixed(2))}×`;
}
