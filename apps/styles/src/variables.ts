// The theme section's variables: every `:root` variable, built in or the
// sheet's own, with the value the screen uses in the theme showing. Changing
// one writes it into the sheet (sheet.ts finds where), as typing it there would.

import { colorPicker, each, memo, type UiNode } from "@idealos/sdk";
import type { Editing } from "./editing.ts";
import { valueRow } from "./row.ts";
import { explainVariable, variableNames, variableRow } from "./rows.ts";
import { fits } from "./rules.ts";
import { isColor, removeVariable, resolve, setVariable, splitHex, variableValues } from "./sheet.ts";

export interface Variables {
  /** Their names, in order. */
  names(): string[];
  /** A row for each that `shown` says to show. */
  rows(shown: (name: string) => boolean): UiNode;
  /** The colour picker's dialog, to put at the end of the window. */
  dialog: UiNode;
}

export function variables(e: Editing): Variables {
  const picker = colorPicker({ title: "Choose a colour" });
  const builtin = memo(() => variableValues(e.builtin()));
  const own = memo(() => variableValues(e.css()));
  const names = () => variableNames(builtin(), own());
  const lookup = (n: string) => e.cascade().variable(n, e.theme());

  const set = async (n: string, v: string) => {
    const s = e.scope();
    if (!fits(v)) {
      e.fail(`${v} can't be a value`);
      return false;
    }
    await e.write(n, (text) => setVariable(text, n, v, s));
    return true;
  };
  const reset = (n: string) => {
    const s = e.scope();
    void e.write(n, (text) => removeVariable(text, n, s));
  };
  return {
    names,
    rows: (shown) =>
      each(
        () => names().filter(shown),
        (n) => n,
        (n) =>
          valueRow(() => variableRow(e.view(), n(), (v) => resolve(v, lookup)), {
            set: (v) => set(n(), v),
            reset: () => reset(n()),
            explain: (row) => explainVariable(row, e.scope(), e.cascade().variableSource(n(), e.theme())),
            show: ({ own }) => own && e.show(own.decl.start, own.decl.end),
            swatch: {
              color: (row) => (isColor(row.resolved) ? row.resolved : null),
              pick: (row) => {
                const hex = splitHex(row.resolved);
                picker.open(hex?.rgb ?? "#808080", (c) => void set(n(), c + (hex?.alpha ?? "")));
              },
            },
          }),
        { gap: 4 },
      ),
    dialog: picker.node,
  };
}
