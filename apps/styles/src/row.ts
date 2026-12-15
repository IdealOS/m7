// A row of the panel, for a property or a variable: a dot for where its value
// is from, its name, its value to change, and a button that puts it back. The
// dot opens what's behind it: the rule, and where the code says it.

import { button, each, hstack, label, signal, textField, vstack, type UiNode } from "@idealos/sdk";
import type { Row } from "./rows.ts";

export interface RowActions {
  /** The value typed, not empty: done once it's in the sheet, and false if it
   * can't be (the field keeps it, to be put right). */
  set(value: string): Promise<boolean>;
  /** Take the sheet's own value out (or a new row with none). */
  reset(): void;
  /** Where the value is from, in words. */
  explain(row: Row): string;
  /** The rule's text, if there's one to show. */
  rule?(row: Row): string | null;
  /** Show the sheet's own declaration in the code. */
  show(row: Row): void;
  /** Give this part a rule of its own for it, from one it shares. */
  splitOff?(row: Row): void;
  /** A swatch before the value, for a colour, and what a click on it does. */
  swatch?: { color(row: Row): string | null; pick(row: Row): void };
  /** It was just added, and has no value yet. */
  draft?: () => boolean;
}

const ICONS = { here: "circle-dot", elsewhere: "circle-dot", builtin: "circle", "normal-state": "circle", unset: "circle-dashed" } as const;

export function valueRow(row: () => Row, on: RowActions): UiNode {
  const [open, setOpen] = signal(false);
  // What was typed stays until it's in the sheet; then the field shows the
  // value in use again, which is another if something beats what was typed.
  const [typed, setTyped] = signal<string | null>(null);
  const submit = (v: string) => {
    const value = v.trim();
    if (value === "") {
      setTyped(v);
      on.reset();
      setTyped(null);
      return;
    }
    setTyped(v);
    void on.set(value).then((done) => done && setTyped(null));
  };
  const swatch = on.swatch;
  const colour = () => swatch?.color(row()) ?? null;
  return vstack(
    { gap: 2 },
    hstack(
      { gap: 6, align: "center" },
      button({
        icon: () => (row().beaten ? "circle-alert" : ICONS[row().origin]),
        size: 12,
        w: 20,
        h: 20,
        class: () => `flat dot ${row().beaten ? "dot-beaten" : row().origin === "here" ? "dot-here" : ""}`,
        onClick: () => setOpen(!open()),
      }),
      label({ text: () => row().name, class: () => (row().own ? "code prop changed" : "code prop"), w: 136, truncate: true }),
      ...(swatch
        ? [
            button({
              label: "",
              w: 22,
              h: 22,
              class: "swatch",
              color: () => colour() ?? "transparent",
              hidden: () => colour() === null,
              onClick: () => swatch.pick(row()),
            }),
            hstack({ w: 22, hidden: () => colour() !== null }),
          ]
        : []),
      textField({
        value: () => typed() ?? row().value,
        placeholder: "Type a value, then Return",
        class: "code",
        w: 80,
        grow: 1,
        onSubmit: submit,
      }),
      // Holds its place while there's nothing to put back.
      hstack(
        { w: 26 },
        button({ icon: "undo-2", class: "flat", w: 26, h: 24, hidden: () => row().own === null && !on.draft?.(), onClick: () => on.reset() }),
      ),
    ),
    each(
      () => (open() || row().beaten ? ["why"] : []),
      (k) => k,
      () =>
        vstack(
          { gap: 6, padding: [2, 32, 6, 26] },
          label({ text: () => on.explain(row()), size: 12, color: "$muted" }),
          label({ text: () => on.rule?.(row()) ?? "", class: "code rule", hidden: () => !open() || !on.rule?.(row()) }),
          hstack(
            { gap: 6, hidden: () => !open() || row().own === null },
            button({ label: "Show in code", onClick: () => on.show(row()) }),
            button({ label: "Split off", hidden: () => row().shared.length === 0 || !on.splitOff, onClick: () => on.splitOff?.(row()) }),
            button({ label: "Reset", onClick: () => on.reset() }),
          ),
        ),
    ),
  );
}
