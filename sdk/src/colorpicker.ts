// The colour picker: a dialog for choosing a colour with sliders, in RGB or HSL
// (COLOR_MODELS in color.ts), with its hex text and a row of swatches. One per
// window is enough: make it, put its `node` last in the view (a dialog is
// drawn over what comes before it, other dialogs too), and `open` it from a
// colour's swatch with the colour and what to do as it changes.
//
//   const picker = colorPicker();
//   button({ label: "", color: value, w: 28, h: 28, onClick: () => picker.open(value(), setValue) });
//   ...
//   vstack({}, ..., picker.node);
//
// Each change is passed on as it's made, so what it colours follows along;
// Cancel puts the colour it was opened with back.

import { COLOR_MODELS, channelTrack, parseHex, toHex, type Rgb } from "./color.ts";
import { signal, untrack } from "./signals.ts";
import { button, dialog, each, hstack, label, rect, select, slider, textField, vstack, type UiNode } from "./ui.ts";

export interface ColorPickerOptions {
  /** Colours to offer as swatches under the sliders. */
  swatches?: readonly string[];
  /** The dialog's title (default "Choose a colour"). */
  title?: string;
}

export interface ColorPicker {
  /** The dialog: put it last in the view. */
  node: UiNode;
  /** Show it with `color` (`#rrggbb`), calling `onChange` with each colour chosen. */
  open(color: string, onChange: (color: string) => void): void;
  /** Close it, keeping the colour. */
  close(): void;
}

const BLACK: Rgb = { r: 0, g: 0, b: 0 };

export function colorPicker(options: ColorPickerOptions = {}): ColorPicker {
  const [open, setOpen] = signal(false);
  const [model, setModel] = signal(0);
  // The channels in the model shown, kept as numbers so that, say, a hue
  // survives lightness going to 0, which `#000000` would forget.
  const [values, setValues] = signal<number[]>([0, 0, 0]);
  const [hexText, setHexText] = signal("#000000");
  let started = "#000000";
  let onChange: (color: string) => void = () => {};

  const m = () => COLOR_MODELS[model()] ?? COLOR_MODELS[0]!;
  const hex = () => toHex(m().to(values()));
  const tell = () => {
    const h = hex();
    setHexText(h);
    onChange(h);
  };
  const setColor = (rgb: Rgb) => {
    setValues(m().from(rgb));
    tell();
  };

  const channel = (i: number) =>
    vstack(
      { gap: 2 },
      hstack(
        { gap: 8, align: "center" },
        label({ text: () => m().channels[i]?.label ?? "", w: 80, size: 13 }),
        slider({
          w: 220,
          min: 0,
          max: () => m().channels[i]?.max ?? 255,
          step: 1,
          value: () => values()[i] ?? 0,
          onChange: (v) => {
            const next = untrack(values).slice();
            next[i] = v;
            setValues(next);
            tell();
          },
        }),
        label({
          text: () => `${Math.round(values()[i] ?? 0)}${m().channels[i]?.unit ?? ""}`,
          w: 44,
          size: 13,
          color: "$muted",
        }),
      ),
      // What the slider runs through, the other channels as they are.
      hstack(
        { gap: 8 },
        vstack({ w: 88 }),
        rect({ w: 204, h: 6, radius: 3, gradient_angle: 90, gradient: () => channelTrack(m(), values(), i) }),
      ),
    );

  const swatches = options.swatches ?? [];
  const node = dialog(
    { hidden: () => !open(), onCancel: () => cancel(), gap: 12, padding: 16, w: 400 },
    label({ text: options.title ?? "Choose a colour", size: 16, weight: "bold" }),
    hstack(
      { gap: 12, align: "center" },
      rect({ w: 56, h: 56, radius: 8, color: hex, border_color: "$border", border_width: 1 }),
      vstack(
        { gap: 6 },
        select({
          options: COLOR_MODELS.map((x) => x.name),
          value: () => m().name,
          onChange: (name) => {
            const rgb = m().to(untrack(values));
            const i = COLOR_MODELS.findIndex((x) => x.name === name);
            if (i < 0) return;
            setModel(i);
            setValues(COLOR_MODELS[i]!.from(rgb));
          },
        }),
        textField({
          w: 110,
          value: hexText,
          placeholder: "#rrggbb",
          onChange: (s) => {
            setHexText(s);
            const rgb = parseHex(s);
            if (rgb) {
              setValues(m().from(rgb));
              onChange(toHex(rgb));
            }
          },
        }),
      ),
    ),
    each(
      () => m().channels.map((_, i) => i),
      (i) => `${m().name}-${i}`,
      (i) => channel(i()),
      { gap: 8 },
    ),
    hstack(
      { gap: 4, hidden: swatches.length === 0 },
      ...swatches.map((c) => button({ label: "", color: c, w: 22, h: 22, onClick: () => setColor(parseHex(c) ?? BLACK) })),
    ),
    hstack(
      { gap: 8 },
      button({ label: "Cancel", onClick: () => cancel() }),
      button({ label: "Done", class: "primary", onClick: () => setOpen(false) }),
    ),
  );

  function cancel() {
    if (untrack(hex) !== started) onChange(started);
    setOpen(false);
  }

  return {
    node,
    open(color, f) {
      const rgb = parseHex(color) ?? BLACK;
      started = toHex(rgb);
      onChange = f;
      setValues(m().from(rgb));
      setHexText(started);
      setOpen(true);
    },
    close: () => setOpen(false),
  };
}
