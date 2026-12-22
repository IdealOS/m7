// A row of the panel, for a property or a variable: a dot for where its value
// is from, its name, a control for its value, and a button that puts it back.
// The dot opens what's behind it: the rule, the value as text, and where the
// code says it.

import { button, each, hstack, label, memo, signal, untrack, vstack, type UiNode } from "@idealos/sdk";
import { type ControlActions, rawField, valueControl } from "./control.ts";
import type { Control } from "./controls.ts";
import { alike, type Row } from "./rows.ts";

export interface RowActions extends ControlActions {
  /** The control its value gets. */
  control(row: Row): Control;
  /** What's wrong with the sheet's value for it, if the compositor says so. */
  mistake(row: Row): string | null;
  /** Where the value is from, in words. */
  explain(row: Row): string;
  /** The rule's text, if there's one to show. */
  rule?(row: Row): string | null;
  /** Show the sheet's own declaration in the code. */
  show(row: Row): void;
  /** Give this part a rule of its own for it, from one it shares. */
  splitOff?(row: Row): void;
  /** It was just added, and has no value yet. */
  draft?: () => boolean;
}

const ICONS = { here: "circle-dot", elsewhere: "circle-dot", app: "package", builtin: "circle", "normal-state": "circle", unset: "circle-dashed" } as const;

/** `now` changes with every edit to the sheet, if only in where things are. */
export function valueRow(now: () => Row, on: RowActions): UiNode {
  const [open, setOpen] = signal(false);
  // What's shown follows this, so an edit redraws only the rows it changes.
  const row = memo(now, alike);
  // (`resolved` changes with any variable the control would look up.)
  const control = memo(() => {
    const r = row();
    return untrack(() => on.control(r));
  });
  const mistake = memo(() => on.mistake(now()));
  const wrong = () => row().beaten || mistake() !== null;
  const dim = () => (row().origin === "normal-state" ? "inherited" : "");
  return vstack(
    { gap: 2 },
    // (Another kind of control can be another shape of row.)
    valueControl(row, control, on, (inline, below) =>
      vstack(
        { gap: 4 },
        hstack(
          { gap: 6, align: "center" },
          button({
            icon: () => (wrong() ? "circle-alert" : ICONS[row().origin]),
            size: 12,
            w: 20,
            h: 20,
            class: () => `flat dot ${wrong() ? "dot-beaten" : row().origin === "here" ? "dot-here" : row().origin === "app" ? "dot-app" : ""}`,
            onClick: () => setOpen(!open()),
          }),
          label({ text: () => row().name, class: () => `code prop ${row().own ? "changed" : row().origin === "normal-state" ? "inherited" : ""}`, w: 136, truncate: true }),
          // Greyed where it's only the Normal state's.
          hstack({ grow: 1, w: 80, class: dim }, inline),
          // Holds its place while there's nothing to put back.
          hstack(
            { w: 26 },
            button({ icon: "undo-2", class: "flat", w: 26, h: 24, hidden: () => row().own === null && !on.draft?.(), onClick: () => on.reset() }),
          ),
        ),
        ...(below ? [hstack({ padding: [0, 32, 2, 26], class: dim }, below)] : []),
      ),
    ),
    label({
      text: () => `The screen leaves this out: ${mistake()}`,
      class: "err mistake-text",
      hidden: () => mistake() === null,
    }),
    each(
      () => (open() || row().beaten ? ["why"] : []),
      (k) => k,
      () =>
        vstack(
          { gap: 6, padding: [2, 32, 6, 26] },
          label({ text: () => on.explain(now()), size: 12, color: "$muted" }),
          label({ text: () => (open() && on.rule?.(now())) || "", class: "code rule", hidden: () => !open() || !on.rule?.(now()) }),
          // (Where the control isn't already that.)
          hstack(
            { gap: 8, align: "center", hidden: () => !open() || control().kind === "text" },
            label({ text: "As text", size: 12, color: "$muted" }),
            rawField(row, on),
          ),
          hstack(
            { gap: 6, hidden: () => !open() || row().own === null },
            button({ label: "Show in code", onClick: () => on.show(now()) }),
            button({ label: "Split off", hidden: () => row().shared.length === 0 || !on.splitOff, onClick: () => on.splitOff?.(now()) }),
            button({ label: "Reset", onClick: () => on.reset() }),
          ),
        ),
    ),
  );
}
