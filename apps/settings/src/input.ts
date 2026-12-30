// The Mouse section's scroll and pointer speeds and the Keyboard section's key repeat, apart from the widgets so it can be tested:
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

// How a mouse moves the pointer: the `input.pointer_speed` (-1 to 1, 0 being
// usual) and `input.pointer_acceleration` ("adaptive" or "flat") settings, which
// the compositor sets on each device (crates/compositor/src/input.rs reads them
// the same way). Unset, a device keeps its own, which for nearly all is a speed
// of 0 and adaptive: that's what's shown.

/** The least and the most the slider sets. The setting goes down to -1, but with
 * acceleration off that all but stops the pointer, leaving no way to undo it by mouse. */
export const POINTER_SPEED_MIN = -0.9;
export const POINTER_SPEED_MAX = 1;

/** The pointer speed a setting's value asks for, as the slider shows it. */
export function pointerSpeed(value: unknown): number {
  return within(value, POINTER_SPEED_MIN, POINTER_SPEED_MAX, 0);
}

/** `Usual`, `+0.5`, `−0.3`: the pointer's speed, as its slider's label. */
export function pointerSpeedLabel(speed: number): string {
  const tenths = Math.round(speed * 10);
  if (tenths === 0) return "Usual";
  return `${tenths > 0 ? "+" : "−"}${(Math.abs(tenths) / 10).toFixed(1)}`;
}

/** Whether a setting's value has the pointer accelerate: unless it's `"flat"`. */
export function pointerAccelerates(value: unknown): boolean {
  return value !== "flat";
}

/** The setting's value for the pointer accelerating or not. */
export function pointerAcceleration(on: boolean): string {
  return on ? "adaptive" : "flat";
}

/** Whether tapping a touchpad clicks, on a device: `true` or `false`. */
export const TAP_TO_CLICK_KEY = "input.tap_to_click";

/** Whether a setting's value has a tap click: unless it's `false`, as the compositor reads it. */
export function tapClicks(value: unknown): boolean {
  return value !== false;
}

// Key repeat: the `input.key_repeat_delay` (milliseconds) and
// `input.key_repeat_rate` (repeats a second) settings, which the compositor
// follows on a device (crates/compositor/src/key_repeat.rs keeps them within
// the same bounds, with the same defaults).

/** The least and the most a key may be held before it repeats, in milliseconds. */
export const REPEAT_DELAY_MIN = 150;
export const REPEAT_DELAY_MAX = 1500;
export const REPEAT_DELAY_DEFAULT = 500;

/** The least and the most times a second a held key may repeat. */
export const REPEAT_RATE_MIN = 2;
export const REPEAT_RATE_MAX = 60;
export const REPEAT_RATE_DEFAULT = 30;

function within(value: unknown, min: number, max: number, unset: number): number {
  if (typeof value !== "number" || !Number.isFinite(value)) return unset;
  return Math.min(max, Math.max(min, value));
}

/** The delay a setting's value asks for, as the compositor reads it. */
export function repeatDelay(value: unknown): number {
  return Math.round(within(value, REPEAT_DELAY_MIN, REPEAT_DELAY_MAX, REPEAT_DELAY_DEFAULT));
}

/** The rate a setting's value asks for, as the compositor reads it. */
export function repeatRate(value: unknown): number {
  return within(value, REPEAT_RATE_MIN, REPEAT_RATE_MAX, REPEAT_RATE_DEFAULT);
}

/** `500 ms`, `1.2 s`: the delay, as its slider's label. */
export function delayLabel(ms: number): string {
  return ms < 1000 ? `${Math.round(ms)} ms` : `${Number((ms / 1000).toFixed(2))} s`;
}

/** `30 per second`: the rate, as its slider's label. */
export function rateLabel(rate: number): string {
  return `${Math.round(rate)} per second`;
}
