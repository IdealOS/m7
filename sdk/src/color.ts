// Colours as numbers, for the colour picker (colorpicker.ts): `#rrggbb` text to
// red, green and blue and back, and the colour models the picker's sliders work
// in. A model is its channels and the way to and from RGB, so another (OKLCH,
// say) is one more entry in COLOR_MODELS.

/** Red, green and blue, each 0 to 255. */
export interface Rgb {
  r: number;
  g: number;
  b: number;
}

/** `#rrggbb` (or `#rrggbbaa`, its alpha left out) as RGB; null if it isn't one. */
export function parseHex(s: string): Rgb | null {
  const m = /^#([0-9a-fA-F]{6})([0-9a-fA-F]{2})?$/.exec(s.trim());
  if (!m) return null;
  const n = parseInt(m[1]!, 16);
  return { r: (n >> 16) & 255, g: (n >> 8) & 255, b: n & 255 };
}

/** RGB as `#rrggbb`, each channel rounded and kept within 0 to 255. */
export function toHex(c: Rgb): string {
  const two = (v: number) => Math.round(Math.min(255, Math.max(0, v))).toString(16).padStart(2, "0");
  return `#${two(c.r)}${two(c.g)}${two(c.b)}`;
}

/** Hue (0 to 360), saturation and lightness (0 to 100). */
export interface Hsl {
  h: number;
  s: number;
  l: number;
}

export function rgbToHsl({ r, g, b }: Rgb): Hsl {
  const [R, G, B] = [r / 255, g / 255, b / 255];
  const max = Math.max(R, G, B);
  const min = Math.min(R, G, B);
  const l = (max + min) / 2;
  const d = max - min;
  if (d === 0) return { h: 0, s: 0, l: l * 100 };
  const s = d / (1 - Math.abs(2 * l - 1));
  let h: number;
  if (max === R) h = ((G - B) / d) % 6;
  else if (max === G) h = (B - R) / d + 2;
  else h = (R - G) / d + 4;
  h *= 60;
  if (h < 0) h += 360;
  return { h, s: s * 100, l: l * 100 };
}

export function hslToRgb({ h, s, l }: Hsl): Rgb {
  const S = s / 100;
  const L = l / 100;
  const c = (1 - Math.abs(2 * L - 1)) * S;
  const hh = (((h % 360) + 360) % 360) / 60;
  const x = c * (1 - Math.abs((hh % 2) - 1));
  const [r, g, b] =
    hh < 1 ? [c, x, 0] : hh < 2 ? [x, c, 0] : hh < 3 ? [0, c, x] : hh < 4 ? [0, x, c] : hh < 5 ? [x, 0, c] : [c, 0, x];
  const m = L - c / 2;
  return { r: (r + m) * 255, g: (g + m) * 255, b: (b + m) * 255 };
}

/** One of a colour model's channels: its name, its range, and its unit. */
export interface Channel {
  label: string;
  max: number;
  unit?: string;
}

/** A way to pick a colour with sliders: its channels, and how they map to RGB. */
export interface ColorModel {
  name: string;
  channels: readonly Channel[];
  from(c: Rgb): number[];
  to(values: readonly number[]): Rgb;
}

export const COLOR_MODELS: readonly ColorModel[] = [
  {
    name: "RGB",
    channels: [
      { label: "Red", max: 255 },
      { label: "Green", max: 255 },
      { label: "Blue", max: 255 },
    ],
    from: (c) => [c.r, c.g, c.b],
    to: ([r = 0, g = 0, b = 0]) => ({ r, g, b }),
  },
  {
    name: "HSL",
    channels: [
      { label: "Hue", max: 360, unit: "°" },
      { label: "Saturation", max: 100, unit: "%" },
      { label: "Lightness", max: 100, unit: "%" },
    ],
    from: (c) => {
      const { h, s, l } = rgbToHsl(c);
      return [h, s, l];
    },
    to: ([h = 0, s = 0, l = 0]) => hslToRgb({ h, s, l }),
  },
];

/**
 * A channel's slider track: the colours it runs through from 0 to its max, the
 * other channels held at `values`. Enough stops that hue's rainbow shows.
 */
export function channelTrack(model: ColorModel, values: readonly number[], channel: number, steps = 7): string[] {
  const max = model.channels[channel]?.max ?? 1;
  return Array.from({ length: steps }, (_, i) => {
    const v = values.slice();
    v[channel] = (max * i) / (steps - 1);
    return toHex(model.to(v));
  });
}
