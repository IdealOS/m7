// Colours as numbers, for the colour picker (colorpicker.ts): `#rrggbb` text to
// red, green and blue and back, and the colour models the picker's sliders work
// in. A model is its channels, the way to and from RGB, and how CSS writes it, so
// another is one more entry in COLOR_MODELS. The maths of each is in csscolor.ts.

import {
  type Hsl, fromPolar, hslToRgb, hwbToRgb, inRange, labToRgb, oklabToRgb, rgbToHsl, rgbToHwb, rgbToLab, rgbToOklab, toPolar,
} from "./csscolor.ts";

export { type Hsl, hslToRgb, rgbToHsl };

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

/** One of a colour model's channels: its name, its range, and its unit. */
export interface Channel {
  label: string;
  /** 0 unless given. */
  min?: number;
  max: number;
  unit?: string;
  /** What its slider moves in, 1 unless given. */
  step?: number;
}

/** A way to pick a colour with sliders: its channels, and how they map to RGB. */
export interface ColorModel {
  name: string;
  channels: readonly Channel[];
  from(c: Rgb): number[];
  to(values: readonly number[]): Rgb;
  /** The colour as CSS writes it in this model (`oklch(66.5% 0.158 247)`). */
  css(values: readonly number[]): string;
}

/** `v` to `digits` decimals at most, with no `-0`. */
function short(v: number, digits: number): string {
  return String(Number(v.toFixed(digits)) + 0);
}

const HUE: Channel = { label: "Hue", max: 360, unit: "°" };
const percent = (label: string): Channel => ({ label, max: 100, unit: "%" });
const around = (label: string, by: number, step: number): Channel => ({ label, min: -by, max: by, step });

/** The models the picker offers. The first three can say no more than sRGB does, so a
 * colour past it comes into them as it shows. */
export const COLOR_MODELS: readonly ColorModel[] = [
  {
    name: "RGB",
    channels: [
      { label: "Red", max: 255 },
      { label: "Green", max: 255 },
      { label: "Blue", max: 255 },
    ],
    from: (c) => {
      const { r, g, b } = inRange(c);
      return [r, g, b];
    },
    to: ([r = 0, g = 0, b = 0]) => ({ r, g, b }),
    css: ([r = 0, g = 0, b = 0]) => toHex({ r, g, b }),
  },
  {
    name: "HSL",
    channels: [HUE, percent("Saturation"), percent("Lightness")],
    from: (c) => {
      const { h, s, l } = rgbToHsl(inRange(c));
      return [h, s, l];
    },
    to: ([h = 0, s = 0, l = 0]) => hslToRgb({ h, s, l }),
    css: ([h = 0, s = 0, l = 0]) => `hsl(${short(h, 1)} ${short(s, 1)}% ${short(l, 1)}%)`,
  },
  {
    name: "HWB",
    channels: [HUE, percent("Whiteness"), percent("Blackness")],
    from: (c) => {
      const { h, w, b } = rgbToHwb(inRange(c));
      return [h, w, b];
    },
    to: ([h = 0, w = 0, b = 0]) => hwbToRgb({ h, w, b }),
    css: ([h = 0, w = 0, b = 0]) => `hwb(${short(h, 1)} ${short(w, 1)}% ${short(b, 1)}%)`,
  },
  {
    name: "Lab",
    channels: [percent("Lightness"), around("Green–red", 125, 1), around("Blue–yellow", 125, 1)],
    from: (c) => [...rgbToLab(c)],
    to: ([l = 0, a = 0, b = 0]) => labToRgb([l, a, b]),
    css: ([l = 0, a = 0, b = 0]) => `lab(${short(l, 1)}% ${short(a, 1)} ${short(b, 1)})`,
  },
  {
    name: "LCH",
    channels: [percent("Lightness"), { label: "Chroma", max: 150 }, HUE],
    from: (c) => [...toPolar(rgbToLab(c), 0.02)],
    to: ([l = 0, c = 0, h = 0]) => labToRgb(fromPolar([l, c, h])),
    css: ([l = 0, c = 0, h = 0]) => `lch(${short(l, 1)}% ${short(c, 1)} ${short(h, 1)})`,
  },
  {
    name: "Oklab",
    channels: [percent("Lightness"), around("Green–red", 0.4, 0.001), around("Blue–yellow", 0.4, 0.001)],
    from: (c) => {
      const [l, a, b] = rgbToOklab(c);
      return [l * 100, a, b];
    },
    to: ([l = 0, a = 0, b = 0]) => oklabToRgb([l / 100, a, b]),
    css: ([l = 0, a = 0, b = 0]) => `oklab(${short(l, 2)}% ${short(a, 4)} ${short(b, 4)})`,
  },
  {
    name: "OKLCH",
    channels: [percent("Lightness"), { label: "Chroma", max: 0.4, step: 0.001 }, HUE],
    from: (c) => {
      const [l, chroma, h] = toPolar(rgbToOklab(c), 0.0002);
      return [l * 100, chroma, h];
    },
    to: ([l = 0, c = 0, h = 0]) => oklabToRgb(fromPolar([l / 100, c, h])),
    css: ([l = 0, c = 0, h = 0]) => `oklch(${short(l, 2)}% ${short(c, 4)} ${short(h, 1)})`,
  },
];

/** The model CSS text is written in (`hsl(...)`, HSL), by its place in
 * COLOR_MODELS; -1 for one in none of them: hex, a name, `color()`. */
export function modelOf(text: string): number {
  const f = /^\s*([a-z]+)\(/i.exec(text)?.[1]?.toLowerCase().replace(/^(rgb|hsl)a$/, "$1");
  return COLOR_MODELS.findIndex((m) => m.name.toLowerCase() === f);
}

/** A channel's value as the picker shows it, to its step. */
export function channelText(channel: Channel, value: number): string {
  return `${short(value, channel.step !== undefined && channel.step < 1 ? 3 : 0)}${channel.unit ?? ""}`;
}

/**
 * A channel's slider track: the colours it runs through from its min to its max,
 * the other channels held at `values`. Enough stops that hue's rainbow shows.
 */
export function channelTrack(model: ColorModel, values: readonly number[], channel: number, steps = 7): string[] {
  const { min = 0, max = 1 } = model.channels[channel] ?? {};
  return Array.from({ length: steps }, (_, i) => {
    const v = values.slice();
    v[channel] = min + ((max - min) * i) / (steps - 1);
    return toHex(model.to(v));
  });
}
