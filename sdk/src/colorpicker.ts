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
//
// `named` adds a tab of colours to choose by name, such as a theme's.

import { COLOR_MODELS, channelTrack, parseHex, toHex, type Rgb } from "./color.ts";
import { signal, untrack } from "./signals.ts";
import { button, buttonGroup, dialog, each, hstack, label, rect, select, slider, textField, vstack, type UiNode, virtualList } from "./ui.ts";

/** A colour to choose by name. */
export interface NamedColor {
  /** What it's called. */
  name: string;
  /** The colour, as CSS writes it, to show beside its name. */
  color: string;
  /** What choosing it gives `onChange` (`var(--accent)`). */
  value: string;
}

export interface ColorPickerOptions {
  /** Colours to offer as swatches under the sliders. */
  swatches?: readonly string[];
  /** The dialog's title (default "Choose a colour"). */
  title?: string;
  /** Colours to choose by name, in a tab of their own with this title. */
  named?: { title: string; colors: () => readonly NamedColor[] };
}

/** What the picker is opened on, besides a colour. */
export interface ColorPickerStart {
  /** The named colour it is now, by its `value`: it opens on that tab. */
  value?: string;
  /** Called when a changed colour is cancelled, in place of `onChange` with the first one. */
  onCancel?: () => void;
}

export interface ColorPicker {
  /** The dialog: put it last in the view. */
  node: UiNode;
  /** Show it with `color` (`#rrggbb`), calling `onChange` with each colour chosen
   * (`#rrggbb`, or a named one's `value`). */
  open(color: string, onChange: (color: string) => void, start?: ColorPickerStart): void;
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
  let from: ColorPickerStart = {};
  let changed = false;
  const named = options.named;
  const names = () => named?.colors() ?? [];
  const [byName, setByName] = signal(false);
  // The named colour chosen, by its value.
  const [chosen, setChosen] = signal<string | undefined>(undefined);

  const m = () => COLOR_MODELS[model()] ?? COLOR_MODELS[0]!;
  const hex = () => toHex(m().to(values()));
  const tell = () => {
    const h = hex();
    setHexText(h);
    custom(h);
  };
  const custom = (h: string) => {
    setChosen(undefined);
    changed = true;
    onChange(h);
  };
  const choose = (c: NamedColor) => {
    setChosen(c.value);
    changed = true;
    onChange(c.value);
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
    ...(named
      ? [
          buttonGroup(
            {},
            { label: named.title, class: () => (byName() ? "primary" : ""), onClick: () => setByName(true) },
            { label: "Custom", class: () => (byName() ? "" : "primary"), onClick: () => setByName(false) },
          ),
          virtualList(
            {
              count: () => names().length,
              rowHeight: 30,
              h: 260,
              hidden: () => !byName(),
              selectable: "single",
              selected: () => [names().findIndex((c) => c.value === chosen())].filter((i) => i >= 0),
              onSelectionChange: ([i]) => {
                const c = i === undefined ? undefined : names()[i];
                if (c && c.value !== chosen()) choose(c);
              },
            },
            (i) =>
              hstack(
                { gap: 8, align: "center", padding: [0, 8] },
                rect({ w: 20, h: 20, radius: 4, color: () => names()[i]?.color ?? "transparent", border_color: "$border", border_width: 1 }),
                label({ text: () => names()[i]?.name ?? "", truncate: true }),
              ),
          ),
        ]
      : []),
    hstack(
      { gap: 12, align: "center", hidden: byName },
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
              custom(toHex(rgb));
            }
          },
        }),
      ),
    ),
    each(
      () => (byName() ? [] : m().channels.map((_, i) => i)),
      (i) => `${m().name}-${i}`,
      (i) => channel(i()),
      { gap: 8 },
    ),
    hstack(
      { gap: 4, hidden: () => byName() || swatches.length === 0 },
      ...swatches.map((c) => button({ label: "", color: c, w: 22, h: 22, onClick: () => setColor(parseHex(c) ?? BLACK) })),
    ),
    hstack(
      { gap: 8 },
      button({ label: "Cancel", onClick: () => cancel() }),
      button({ label: "Done", class: "primary", onClick: () => setOpen(false) }),
    ),
  );

  function cancel() {
    if (changed) {
      if (from.onCancel) from.onCancel();
      else onChange(from.value ?? started);
    }
    setOpen(false);
  }

  return {
    node,
    open(color, f, start = {}) {
      const rgb = parseHex(color) ?? BLACK;
      started = toHex(rgb);
      onChange = f;
      from = start;
      changed = false;
      setChosen(start.value);
      setByName(named !== undefined && start.value !== undefined);
      setValues(m().from(rgb));
      setHexText(started);
      setOpen(true);
    },
    close: () => setOpen(false),
  };
}
