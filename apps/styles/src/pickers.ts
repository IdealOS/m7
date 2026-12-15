// The dialogs values are chosen in: the colour picker, with a tab of the
// theme's colours, and the fonts installed. One of each serves every row. What's
// chosen applies as it's chosen, and Cancel puts back what the sheet said.

import { button, colorPicker, dialog, hstack, label, memo, signal, textField, virtualList, vstack, type UiNode } from "@idealos/sdk";
import { isSize, shownColor, withAlpha } from "./controls.ts";
import type { Editing } from "./editing.ts";
import type { Row } from "./rows.ts";
import { resolve, variableValues } from "./sheet.ts";

/** Where a choice goes: a row's value. */
export interface Target {
  set(value: string, dragging?: boolean): Promise<boolean>;
  reset(): void;
}

export interface Pickers {
  /** Choose a colour for `row`, which is the variable `name` now, or null. */
  color(row: Row, name: string | null, to: Target): void;
  /** Choose a font: `choose` hears each tried. */
  font(row: Row, family: string | null, choose: (family: string | null) => void, to: Target): void;
  /** The variables that are sizes, but for the one a row is for. */
  sizes(but: string): string[];
  /** To put at the end of the window. */
  dialogs: UiNode[];
}

export function pickers(e: Editing, installed: readonly string[]): Pickers {
  const lookup = (n: string) => e.cascade().variable(n, e.theme());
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

  /** What puts `row` back as it was. */
  const restore = (row: Row, to: Target) => () => {
    if (row.own) void to.set(row.own.decl.value);
    else to.reset();
  };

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
    color: (row, name, to) => {
      const c = shownColor(row.resolved);
      setForName(row.name);
      picker.open(c?.rgb ?? "#808080", (v) => void to.set(withAlpha(v, c?.alpha ?? ""), true), {
        value: name === null ? undefined : `var(${name})`,
        onCancel: restore(row, to),
      });
    },
    font: (row, family, f, to) => {
      setFind("");
      setFont(family);
      let changed = false;
      choose = (name) => {
        changed = true;
        f(name);
      };
      cancel = () => {
        if (changed) restore(row, to)();
        setFontOpen(false);
      };
      setFontOpen(true);
    },
    sizes: (but) => all().flatMap(({ name, value }) => (name !== but && isSize(value) ? [name] : [])),
    dialogs: [picker.node, fonts],
  };
}
