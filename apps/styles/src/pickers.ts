// The dialogs values are chosen in: the colour picker, with a tab of the
// theme's colours, the fonts installed, and the icons. One of each serves every row. What's
// chosen applies as it's chosen, and Cancel puts back what the sheet said.

import { button, colorPicker, dialog, hstack, installedPalettes, label, memo, signal, textField, virtualList, vstack, type UiNode } from "@idealos/sdk";
import { isSize, shownColor, withAlpha } from "./controls.ts";
import type { Editing } from "./editing.ts";
import { iconsFor } from "./icons.ts";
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
  /** Choose an icon for what's called `name`: `choose` hears each tried. */
  icon(name: string, from: string, choose: (icon: string) => void, cancel: () => void): void;
  /** The variables that are sizes, but for the one a row is for. */
  sizes(but: string): string[];
  /** To put at the end of the window. */
  dialogs: UiNode[];
}

/** Icons to a row of the picker. */
const ACROSS = 8;
export function pickers(e: Editing, installed: readonly string[], icons: readonly string[]): Pickers {
  const lookup = (n: string) => e.cascade().variable(n, e.theme());
  const shown = (c: Color | null) => c && shownColor(resolve(printColor(c), lookup));
  // Every variable, with what it comes to in the theme shown.
  const all = memo(() => {
    const names = new Set([...variableValues(e.builtin()).keys(), ...variableValues(e.shipped()).keys(), ...variableValues(e.css()).keys()]);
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
  const picker = colorPicker({ title: "Choose a colour", format: "css", palettes: installedPalettes(), named: { title: "Theme", colors } });

  const [fontOpen, setFontOpen] = signal(false);
  const [find, setFind] = signal("");
  const [font, setFont] = signal<string | null>(null);
  let choose: (family: string | null) => void = () => {};
  let cancel = () => {};
  const found = memo(() => installed.filter((f) => f.toLowerCase().includes(find().trim().toLowerCase())));
  const fonts = dialog(
    { hidden: () => !fontOpen(), onCancel: () => cancel(), gap: 12, padding: 16, w: 360 },
    label({ text: "Choose a font", size: 16, weight: "bold" }),
    textField({ search: true, placeholder: "Find a font", value: find, onChange: setFind }),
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

  const [iconOpen, setIconOpen] = signal(false);
  const [iconFor, setIconFor] = signal("");
  const [findIcon, setFindIcon] = signal("");
  const [icon, setIcon] = signal("");
  let chooseIcon: (name: string) => void = () => {};
  let cancelIcon = () => {};
  const foundIcons = memo(() => iconsFor(icons, findIcon()));
  const iconDialog = dialog(
    { hidden: () => !iconOpen(), onCancel: () => cancelIcon(), gap: 12, padding: 16, w: 360 },
    label({ text: "Choose an icon", size: 16, weight: "bold" }),
    label({ text: () => `${iconFor()}: ${icon()}`, class: "code", color: "$muted", truncate: true }),
    textField({ search: true, placeholder: "Find an icon", value: findIcon, onChange: setFindIcon }),
    virtualList({ count: () => Math.ceil(foundIcons().length / ACROSS), rowHeight: 40, h: 280 }, (row) =>
      hstack(
        { gap: 4, align: "center" },
        ...Array.from({ length: ACROSS }, (_, i) => {
          const name = () => foundIcons()[row * ACROSS + i] ?? "";
          return button({
            icon: name,
            size: 18,
            w: 36,
            h: 36,
            class: () => (name() === icon() ? "primary" : "flat"),
            hidden: () => name() === "",
            onClick: () => {
              setIcon(name());
              chooseIcon(name());
            },
          });
        }),
      ),
    ),
    label({ text: "No icon by that name.", color: "$muted", hidden: () => foundIcons().length > 0 }),
    hstack(
      { gap: 8 },
      button({ label: "Cancel", onClick: () => cancelIcon() }),
      vstack({ grow: 1 }),
      button({ label: "Done", class: "primary", onClick: () => setIconOpen(false) }),
    ),
  );

  return {
    shown,
    color: (name, from, f, undo) => {
      const c = shown(from);
      setForName(name);
      // As it's written, if that's a colour, so the picker opens in its form.
      const written = from?.type === "literal" && !from.text.includes(",") ? from.text : c?.rgb;
      picker.open(written ?? "#808080", (v) => f(withAlpha(v, c?.alpha ?? "")), {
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
    icon: (name, from, f, undo) => {
      setIconFor(name);
      setFindIcon("");
      setIcon(from);
      let changed = false;
      chooseIcon = (to) => {
        changed = true;
        f(to);
      };
      cancelIcon = () => {
        if (changed) undo();
        setIconOpen(false);
      };
      setIconOpen(true);
    },
    sizes: (but) => all().flatMap(({ name, value }) => (name !== but && isSize(value) ? [name] : [])),
    dialogs: [picker.node, fonts, iconDialog],
  };
}
