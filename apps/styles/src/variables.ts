// The theme section's variables: every `:root` variable, built in, from
// the app's sheet or the edited one's own, with the value the screen uses in the theme showing. Changing
// one writes it into the sheet (sheet.ts finds where), as typing it there would.

import { each, memo, type UiNode } from "@idealos/sdk";
import { resolveAll } from "./cascade.ts";
import { variableControl } from "./controls.ts";
import type { Editing } from "./editing.ts";
import type { Pickers } from "./pickers.ts";
import { valueRow } from "./row.ts";
import { explainVariable, mistakeIn, variableNames, variableRow } from "./rows.ts";
import { fits, isRoot } from "./rules.ts";
import { removeVariable, setVariable, variableValues } from "./sheet.ts";

export interface Variables {
  /** Their names, in order. */
  names(): string[];
  /** A row for each that `shown` says to show. */
  rows(shown: (name: string) => boolean): UiNode;
}

const sameList = (a: readonly string[], b: readonly string[]) => a.join() === b.join();

export function variables(e: Editing, pickers: Pickers): Variables {
  const builtin = memo(() => variableValues(e.builtin()));
  const shipped = memo(() => variableValues(e.shipped()));
  const own = memo(() => variableValues(e.css()));
  const names = memo(() => variableNames(builtin(), shipped(), own()), sameList);
  const lookup = (n: string) => e.cascade().variable(n, e.theme());

  const set = async (n: string, v: string, dragging?: boolean) => {
    const s = e.scope();
    if (!fits(v)) {
      e.fail(`${v} can't be a value`);
      return false;
    }
    await e.write(n, (text) => setVariable(text, n, v, s), dragging);
    e.changed((all) => all.filter((r) => isRoot(r) && r.scope === s).flatMap((r) => r.decls).findLast((d) => d.name === n));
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
          valueRow(memo(() => variableRow(e.view(), n(), (v) => resolveAll(v, lookup))), {
            pickers,
            control: (row) => variableControl(row.name, row.value, lookup),
            mistake: (row) => mistakeIn(row, e.mistakes(), e.marks()),
            set: (v, dragging) => set(n(), v, dragging),
            reset: () => reset(n()),
            explain: (row) => explainVariable(row, e.scope(), e.cascade().variableSource(n(), e.theme())),
            show: ({ own }) => own && e.show(own.decl.start, own.decl.end),
          }),
        { gap: 4 },
      ),
  };
}
