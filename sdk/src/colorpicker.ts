// The colour picker: a dialog for choosing a colour with sliders, in any of
// COLOR_MODELS (color.ts: RGB, HSL, Oklab, OKLCH...), as text in any form CSS has, or
// from a palette's swatches (palettes.ts). One per window is enough: make it, put
// its `node` last in the view (a dialog is drawn over what comes before it, other
// dialogs too), and `open` it from a colour's swatch with the colour and what to do
// as it changes.
//
//   const picker = colorPicker();
//   button({ label: "", color: value, w: 28, h: 28, onClick: () => picker.open(value(), setValue) });
//   ...
//   vstack({}, ..., picker.node);
//
// Each change is passed on as it's made, so what it colours follows along;
// Cancel puts the colour it was opened with back.
//
// `named` adds a tab of colours to choose by name, such as a theme's. `palettes`
// offers more than Open Color: `installedPalettes()` is all there are.

import { COLOR_MODELS, channelText, channelTrack, modelOf, toHex, type Rgb } from "./color.ts";
import { parseCssColor } from "./csscolor.ts";
import { OPEN_COLOR, type Palette } from "./palettes.ts";
import { paletteTab } from "./palettetab.ts";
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
  /** What `onChange` gets for a colour that isn't a named one: `#rrggbb` ("hex",
   * unless given), or as CSS writes it in the model or palette it was picked in
   * ("css": `oklch(66.5% 0.158 247)`), for a style sheet. */
  format?: "hex" | "css";
  /** The palettes to offer, in place of Open Color alone. */
  palettes?: () => readonly Palette[];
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
  /** Show it with `color` (as CSS writes it), calling `onChange` with each colour
   * chosen (in the picker's `format`, or a named one's `value`). It opens in the
   * model `color` is written in, or for hex the one it was last in. */
  open(color: string, onChange: (color: string) => void, start?: ColorPickerStart): void;
  /** Close it, keeping the colour. */
  close(): void;
}

const BLACK: Rgb = { r: 0, g: 0, b: 0 };
type Tab = "named" | "palettes" | "custom";

export function colorPicker(options: ColorPickerOptions = {}): ColorPicker {
  const [open, setOpen] = signal(false);
  const [model, setModel] = signal(0);
  // The channels in the model shown, kept as numbers so that, say, a hue
  // survives lightness going to 0, which `#000000` would forget.
  const [values, setValues] = signal<number[]>([0, 0, 0]);
  const [text, setText] = signal("#000000");
  let started = "#000000";
  let onChange: (color: string) => void = () => {};
  let from: ColorPickerStart = {};
  let changed = false;
  const named = options.named;
  const names = () => named?.colors() ?? [];
  const [tab, setTab] = signal<Tab>("custom");
  // The named colour chosen, by its value.
  const [chosen, setChosen] = signal<string | undefined>(undefined);

  const m = () => COLOR_MODELS[model()] ?? COLOR_MODELS[0]!;
  const hex = () => toHex(m().to(values()));
  const css = options.format === "css";
  /** Say the colour is what the sliders make it. */
  const tell = () => {
    const t = m().css(values());
    setText(t);
    custom(css ? t : hex());
  };
  /** Pass on a colour chosen, `name` being the named one it is, if it is one. */
  const custom = (c: string, name?: string) => {
    setChosen(name);
    changed = true;
    onChange(c);
  };
  /** Move the sliders to `color`, in the model it's written in if it's one's. */
  const move = (color: string): Rgb | null => {
    const rgb = parseCssColor(color);
    if (!rgb) return null;
    const i = modelOf(color);
    if (i >= 0) setModel(i);
    setValues(untrack(m).from(rgb));
    return rgb;
  };
  /** Choose a swatch's colour, which stays as its palette writes it. */
  const swatch = (color: string) => {
    if (!move(color)) return;
    setText(untrack(() => m().css(values())));
    custom(css ? color : untrack(hex));
  };

  const channel = (i: number) =>
    vstack(
      { gap: 2 },
      hstack(
        { gap: 8, align: "center" },
        label({ text: () => m().channels[i]?.label ?? "", w: 80, size: 13 }),
        slider({
          w: 220,
          min: () => m().channels[i]?.min ?? 0,
          max: () => m().channels[i]?.max ?? 255,
          step: () => m().channels[i]?.step ?? 1,
          value: () => values()[i] ?? 0,
          onChange: (v) => {
            const next = untrack(values).slice();
            next[i] = v;
            setValues(next);
            tell();
          },
        }),
        label({
          text: () => {
            const c = m().channels[i];
            return c ? channelText(c, values()[i] ?? 0) : "";
          },
          w: 44,
          size: 13,
          color: "$muted",
        }),
      ),
      // What the slider runs through, the other channels as they are.
      hstack(
        { gap: 8 },
        vstack({ w: 88 }),
        rect({ w: 204, h: 6, radius: 3, gradient_angle: 90, gradient: () => channelTrack(m(), values(), i, 13) }),
      ),
    );

  const palettes = options.palettes ?? (() => [OPEN_COLOR]);
  const shownPalette = signal(OPEN_COLOR.name);
  const swatches = options.swatches ?? [];
  const tabs: [Tab, string][] = [...(named ? [["named", named.title] as [Tab, string]] : []), ["palettes", "Palettes"], ["custom", "Custom"]];
  const node = dialog(
    { hidden: () => !open(), onCancel: () => cancel(), gap: 12, padding: 16, w: 400 },
    label({ text: options.title ?? "Choose a colour", size: 16, weight: "bold" }),
    buttonGroup({}, ...tabs.map(([t, title]) => ({ label: title, class: () => (tab() === t ? "primary" : ""), onClick: () => setTab(t) }))),
    ...(named
      ? [
          virtualList(
            {
              count: () => names().length,
              rowHeight: 30,
              h: 260,
              hidden: () => tab() !== "named",
              selectable: "single",
              selected: () => [names().findIndex((c) => c.value === chosen())].filter((i) => i >= 0),
              onSelectionChange: ([i]) => {
                const c = i === undefined ? undefined : names()[i];
                if (c && c.value !== chosen()) custom(c.value, c.value);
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
    // (Made only while they show: a palette may have hundreds of swatches.)
    each(
      () => (open() && tab() === "palettes" ? [0] : []),
      () => "palettes",
      () => paletteTab({ palettes, shown: shownPalette, hex, onChoose: swatch }),
      { hidden: () => tab() !== "palettes" },
    ),
    hstack(
      { gap: 12, align: "center", hidden: () => tab() !== "custom" },
      rect({ w: 56, h: 56, radius: 8, color: hex, border_color: "$border", border_width: 1 }),
      vstack(
        { gap: 6, grow: 1 },
        select({
          options: COLOR_MODELS.map((x) => x.name),
          value: () => m().name,
          onChange: (name) => {
            const rgb = m().to(untrack(values));
            const i = COLOR_MODELS.findIndex((x) => x.name === name);
            if (i < 0) return;
            setModel(i);
            setValues(COLOR_MODELS[i]!.from(rgb));
            // The same colour, so there's nothing to say; only its text is another.
            setText(COLOR_MODELS[i]!.css(untrack(values)));
          },
        }),
        textField({
          value: text,
          placeholder: "#339af0, oklch(66.5% 0.158 247)",
          onChange: (s) => {
            setText(s);
            // Hex is heard whole: `#339` is on its way to `#339af0`.
            const short = /^#[0-9a-f]{3,4}$/i.test(s.trim());
            if (!short && move(s)) custom(css ? s.trim() : untrack(hex));
          },
        }),
        // (RGB's text is its hex already.)
        label({ text: hex, size: 13, color: "$muted", hidden: () => model() === 0 }),
      ),
    ),
    each(
      () => (tab() !== "custom" ? [] : m().channels.map((_, i) => i)),
      (i) => `${m().name}-${i}`,
      (i) => channel(i()),
      { gap: 8, hidden: () => tab() !== "custom" },
    ),
    hstack(
      { gap: 4, hidden: () => tab() !== "custom" || swatches.length === 0 },
      ...swatches.map((c) => button({ label: "", color: c, w: 22, h: 22, onClick: () => swatch(c) })),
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
      // (The model the text will be in is known once the sliders have moved.)
      if (!move(color)) setValues(untrack(m).from(BLACK));
      setText(untrack(() => m().css(values())));
      started = css && parseCssColor(color) ? color : untrack(hex);
      onChange = f;
      from = start;
      changed = false;
      setChosen(start.value);
      setTab(named && start.value !== undefined ? "named" : "custom");
      setOpen(true);
    },
    close: () => setOpen(false),
  };
}
