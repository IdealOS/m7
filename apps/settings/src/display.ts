// The Display section's settings that need more than `value === true`, apart from
// the widgets so they can be tested. The compositor follows the same documents.

/** Whether window title bars are candy canes (red and white stripes). Off with no
 * document. */
export const CANDY_CANE_KEY = "appearance.candy_cane_title_bars";
/** Whether the desktop's Apps menu opens as a pie menu rather than a list; off without it. */
export const PIE_MENU_KEY = "desktop.pie_menu";

/** Whether app windows cast a soft shadow. */
export const WINDOW_SHADOWS_KEY = "display.window_shadows";

/**
 * Whether window shadows are on, as the compositor reads the setting: on with no
 * document (the default), otherwise only for the value `true`.
 */
export function shadowsOn(doc: { data: { value?: unknown } } | undefined): boolean {
  return doc === undefined || doc.data.value === true;
}

/** How windows minimize into their entry in the top bar, and grow back out. */
export const MINIMIZE_EFFECT_KEY = "appearance.minimize_effect";

/** The choices, as the setting stores them and as they read. */
export const MINIMIZE_CHOICES: readonly (readonly ["scale" | "genie", string])[] = [
  ["scale", "Scale"],
  ["genie", "Genie"],
];

/** The effect the compositor uses for a setting's value: Genie only for
 * `"genie"`, Scale for anything else (no document too). */
export function minimizeEffect(value: unknown): "scale" | "genie" {
  return value === "genie" ? "genie" : "scale";
}

/** Whether the compositor corrects sRGB's colours for the monitor's own. Off with no
 * document; on only for the value `true`. */
export const COLOR_CORRECTION_KEY = "display.color_correction";

/** What to say of the correction for monitor `name`, which it does something for or not. */
export function correctionNote(name: string, correctable: boolean): string {
  return correctable
    ? `Shows colours as they were meant on the ${name}, going by what it says of itself. Moving windows and playing video take more work with this on.`
    : `The ${name} says its colours are already close to what apps draw in, so there's nothing to correct.`;
}

/** Whether the compositor overlaps the next frame's CPU work with this one's GPU
 * work (flipping to a frame once it's submitted). On with no document; with one, on
 * only for the value `true`, as the compositor reads it. */
export const GPU_OVERLAP_KEY = "display.gpu_overlap";

/** Whether the overlap is on, by its setting's document. */
export function gpuOverlapOn(doc: { data: { value?: unknown } } | undefined): boolean {
  return doc === undefined || doc.data.value === true;
}

/** Whether the compositor shows the desktop background on a display layer of its
 * own, under the windows, so frames needn't draw it. On with no document; with one,
 * on only for the value `true`, as the compositor reads it. */
export const BACKGROUND_PLANE_KEY = "display.background_plane";

/** Whether the background plane is on, by its setting's document. */
export function backgroundPlaneOn(doc: { data: { value?: unknown } } | undefined): boolean {
  return doc === undefined || doc.data.value === true;
}

/** How long without input before the display sleeps by itself, in whole minutes;
 * `0` is never. The compositor sleeps after `DEFAULT_SLEEP_MINUTES` without it. */
export const SLEEP_AFTER_KEY = "display.sleep_after_minutes";

/** The compositor's time without the setting (`sleep::DEFAULT_AFTER`). */
export const DEFAULT_SLEEP_MINUTES = 10;

/** How long without input before a laptop on battery sleeps, the whole of it, in the same
 * way; `DEFAULT_IDLE_SLEEP_MINUTES` without it. */
export const IDLE_SLEEP_KEY = "power.sleep_after_minutes";

/** The compositor's time without that setting (`idle::DEFAULT_AFTER`). */
export const DEFAULT_IDLE_SLEEP_MINUTES = 15;

/** The times offered, in minutes, and how each reads. */
export const SLEEP_CHOICES: readonly (readonly [number, string])[] = [
  [1, "1 minute"],
  [2, "2 minutes"],
  [5, "5 minutes"],
  [10, "10 minutes"],
  [15, "15 minutes"],
  [30, "30 minutes"],
  [60, "1 hour"],
  [0, "Never"],
];

/**
 * The minutes the setting's value means, as the compositor reads it: a whole
 * number of minutes, `0` for never, and anything else (no document included) the
 * default.
 */
export function sleepMinutes(value: unknown, unset = DEFAULT_SLEEP_MINUTES): number {
  return typeof value === "number" && Number.isInteger(value) && value >= 0 ? value : unset;
}

/** How `minutes` reads in the menu; a time set some other way is offered as it is. */
export function sleepLabel(minutes: number): string {
  return SLEEP_CHOICES.find(([m]) => m === minutes)?.[1] ?? `${minutes} minutes`;
}

/** The menu's labels, with `minutes` first if it isn't among the times offered. */
export function sleepOptions(minutes: number): string[] {
  const labels = SLEEP_CHOICES.map(([, l]) => l);
  const now = sleepLabel(minutes);
  return labels.includes(now) ? labels : [now, ...labels];
}

/** The minutes a menu label stands for, if it's one of `SLEEP_CHOICES`. */
export function sleepFrom(label: string): number | undefined {
  return SLEEP_CHOICES.find(([, l]) => l === label)?.[0];
}

/** The weight regular text is drawn at, a font's own scale: 400 is as it comes. */
export const FONT_WEIGHT_KEY = "appearance.font_weight";
export const MIN_FONT_WEIGHT = 300;
export const MAX_FONT_WEIGHT = 700;
export const FONT_WEIGHT_STEP = 25;

/** The font weight the setting's value means, as the compositor reads it. */
export function fontWeightOf(value: unknown): number {
  if (typeof value !== "number" || !Number.isFinite(value)) return 400;
  const step = Math.round(value / FONT_WEIGHT_STEP) * FONT_WEIGHT_STEP;
  return Math.min(MAX_FONT_WEIGHT, Math.max(MIN_FONT_WEIGHT, step));
}

/** How much heavier dark text is drawn, 0 (as it is) to MAX_TEXT_WEIGHT; DEFAULT_TEXT_WEIGHT without a document. */
export const TEXT_WEIGHT_KEY = "appearance.text_weight";
export const MAX_TEXT_WEIGHT = 2;
export const DEFAULT_TEXT_WEIGHT = 1.2;

/** The weight the setting's value means, as the compositor reads it. */
export function textWeightOf(value: unknown): number {
  if (typeof value !== "number" || !Number.isFinite(value)) return DEFAULT_TEXT_WEIGHT;
  return Math.min(MAX_TEXT_WEIGHT, Math.max(0, value));
}

/** The weight as the slider shows it: "60%" of the heaviest. */
export const textWeightLabel = (weight: number): string => `${Math.round((weight / MAX_TEXT_WEIGHT) * 100)}%`;

/** The backlight's level, a percentage; as it is without a document. */
export const BRIGHTNESS_KEY = "display.brightness";
/** The dimmest it goes (`panel::DIMMEST`): never off. */
export const DIMMEST = 5;

/** The backlight's level to show: the setting's, or without one what the screen said. */
export function brightnessOf(value: unknown, now: number | null | undefined): number {
  const level = typeof value === "number" && Number.isFinite(value) ? value : (now ?? 100);
  return Math.round(Math.min(100, Math.max(DIMMEST, level)));
}

/** The power the picture's values are raised to by the display; 1, as it is, without a document. */
export const GAMMA_KEY = "display.gamma";
/** The gammas offered (`panel::GAMMAS`). */
export const GAMMAS = { min: 0.6, max: 1.6, step: 0.05 } as const;

/** The gamma the setting's value means, as the compositor reads it. */
export function gammaOf(value: unknown): number {
  if (typeof value !== "number" || !Number.isFinite(value)) return 1;
  return Math.min(GAMMAS.max, Math.max(GAMMAS.min, value));
}
