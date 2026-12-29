// The colour picker's Palettes tab: which palette, and its colours as swatches, the
// one that's the colour now with a ring round it.

import { toHex } from "./color.ts";
import { parseCssColor } from "./csscolor.ts";
import type { Palette, PaletteColor } from "./palettes.ts";
import { type Signal, untrack } from "./signals.ts";
import { each, hstack, label, pressable, rect, select, virtualList, vstack, type UiNode } from "./ui.ts";

/** Colours to a row, for a palette that doesn't say. */
const COLUMNS = 10;
/** The swatches' room across, the space between two, and a row's height. */
const ACROSS = 356;
const GAP = 4;
const ROW = 20;
/** Rows of swatches shown before they scroll: all of Open Color's. */
const MOST_ROWS = 14;

export interface PaletteTabProps {
  palettes: () => readonly Palette[];
  /** The name of the palette shown, kept by the picker from one opening to the next. */
  shown: Signal<string>;
  /** The colour now, as `#rrggbb`. */
  hex: () => string;
  /** A swatch was clicked: its colour, as its palette writes it. */
  onChoose: (color: string) => void;
}

export function paletteTab({ palettes, shown: [name, setName], hex, onChoose }: PaletteTabProps): UiNode {
  const palette = (): Palette => palettes().find((p) => p.name === name()) ?? palettes()[0] ?? { name: "", colors: [] };
  const across = () => palette().columns ?? Math.min(COLUMNS, palette().colors.length);
  const rows = () => Math.ceil(palette().colors.length / Math.max(1, across()));
  const isNow = (c: PaletteColor | undefined) => {
    const rgb = c && parseCssColor(c.color);
    return rgb !== undefined && rgb !== null && toHex(rgb) === hex();
  };
  return vstack(
    { gap: 8 },
    // Which palette, and the colour as it is, by its name there if it has one.
    hstack(
      { gap: 8, align: "center" },
      select({ options: () => palettes().map((p) => p.name), value: () => palette().name, onChange: setName }),
      rect({ w: 20, h: 20, radius: 4, color: hex, border_color: "$border", border_width: 1 }),
      label({
        text: () => {
          const c = palette().colors.find(isNow);
          return c?.name ? `${c.name}, ${hex()}` : hex();
        },
        size: 13,
        color: "$muted",
        truncate: true,
        grow: 1,
      }),
    ),
    each(
      () => [palette()],
      // Made again for another palette, and for one whose rows changed.
      (p) => `${p.name} ${across()}`,
      () =>
        virtualList({ count: rows, rowHeight: ROW, h: () => ROW * Math.min(MOST_ROWS, Math.max(1, rows())) }, (row) =>
          hstack(
            { gap: GAP, align: "center" },
            ...Array.from({ length: untrack(across) }, (_, i) => {
              const n = untrack(across);
              const c = () => palette().colors[row * n + i];
              const ring = () => c() !== undefined && isNow(c());
              return pressable(
                { label: () => c()?.name ?? c()?.color ?? "", hidden: () => c() === undefined, onClick: () => c() && onChoose(c()!.color) },
                rect({
                  w: Math.floor((ACROSS - GAP * (n - 1)) / n),
                  h: ROW - GAP,
                  radius: 4,
                  color: () => c()?.color ?? "transparent",
                  border_color: () => (ring() ? "$text" : "$border"),
                  border_width: () => (ring() ? 2 : 1),
                }),
              );
            }),
          ),
        ),
    ),
  );
}
