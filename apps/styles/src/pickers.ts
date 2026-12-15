// The dialogs values are chosen in: the colour picker, with a tab of the
// theme's colours, and the fonts installed. One of each serves every row. What's
// chosen applies as it's chosen, and Cancel puts back what the sheet said.

import { button, colorPicker, dialog, hstack, label, memo, signal, textField, virtualList, vstack, type UiNode } from "@idealos/sdk";
import { isSize, shownColor, withAlpha } from "./controls.ts";
import type { Editing } from "./editing.ts";
import { resolve, variableValues } from "./sheet.ts";
import { type Color, printColor } from "./values.ts";

export interface Pickers {
  /** Choose a colour in place of `from`, for what's called `name` (a variable
   * can't be itself). `choose` hears each tried, as written; `cancel` puts back
   * what there was. */
  color(name: string, from: Color | null, choose: (value: string) => void, cancel: () => void): void;
  /** What a colour comes to in the theme shown, or null if that isn't known. */
  shown(color: Color | null): { rgb: string; alpha: string } | null;
  /** Choose a font: `choose` hears each tried. */
  font(family: string | null, choose: (family: string | null) => void, cancel: () => void): void;
  /** The variables that are sizes, but for the one a row is for. */
  sizes(but: string): string[];
  /** To put at the end of the window. */
  dialogs: UiNode[];
}

export function pickers(e: Editing, installed: readonly string[]): Pickers {
  const lookup = (n: string) => e.cascade().variable(n, e.theme());
  const shown = (c: Color | null) => c && shownColor(resolve(printColor(c), lookup));
  // Every variable, with what it comes to in the theme shown.
  const all = memo(() => {
    const names = new Set([...variableValues(e.builtin()).keys(), ...variableValues(e.css()).keys()]);
    return [...names].map((name) => ({ name, value: resolve(`var(${name})`, lookup) }));
  });
  // The one the picker is choosing for can't be itself.
  const [forName, setForName] = signal("");
  const colors = memo(() =>
    all().flatMap(({ name, value }) => {
      const c = name === forName() ? null : shownColor(value);
      return c ? [{ name, color: c.rgb + c.alpha, value: `var(${name})` }] : [];
    }),
  );
  const picker = colorPicker({ title: "Choose a colour", named: { title: "Theme", colors } });

  const [fontOpen, setFontOpen] = signal(false);
  const [find, setFind] = signal("");
  const [font, setFont] = signal<string | null>(null);
  let choose: (family: string | null) => void = () => {};
  let cancel = () => {};
  const found = memo(() => installed.filter((f) => f.toLowerCase().includes(find().trim().toLowerCase())));
  const fonts = dialog(
    { hidden: () => !fontOpen(), onCancel: () => cancel(), gap: 12, padding: 16, w: 360 },
    label({ text: "Choose a font", size: 16, weight: "bold" }),
    textField({ placeholder: "Find a font", value: find, onChange: setFind }),
    virtualList(
      {
        count: () => found().length,
        rowHeight: 28,
        h: 260,
        selectable: "single",
        selected: () => [found().indexOf(font() ?? "")].filter((i) => i >= 0),
        onSelectionChange: ([i]) => {
          const name = i === undefined ? undefined : found()[i];
          if (name === undefined || name === font()) return;
          setFont(name);
          choose(name);
        },
        onActivate: () => setFontOpen(false),
      },
      (i) => hstack({ align: "center", padding: [0, 8] }, label({ text: () => found()[i] ?? "", truncate: true })),
    ),
    label({ text: "No font by that name.", color: "$muted", hidden: () => found().length > 0 }),
    hstack(
      { gap: 8 },
      button({ label: "Cancel", onClick: () => cancel() }),
      button({
        label: "Only the fallback",
        onClick: () => {
          setFont(null);
          choose(null);
          setFontOpen(false);
        },
      }),
      vstack({ grow: 1 }),
      button({ label: "Done", class: "primary", onClick: () => setFontOpen(false) }),
    ),
  );

  return {
    shown,
    color: (name, from, f, undo) => {
      const c = shown(from);
      setForName(name);
      picker.open(c?.rgb ?? "#808080", (v) => f(withAlpha(v, c?.alpha ?? "")), {
        value: from?.type === "var" ? `var(${from.name})` : undefined,
        onCancel: undo,
      });
    },
    font: (family, f, undo) => {
      setFind("");
      setFont(family);
      let changed = false;
      choose = (name) => {
        changed = true;
        f(name);
      };
      cancel = () => {
        if (changed) undo();
        setFontOpen(false);
      };
      setFontOpen(true);
    },
    sizes: (but) => all().flatMap(({ name, value }) => (name !== but && isSize(value) ? [name] : [])),
    dialogs: [picker.node, fonts],
  };
}
