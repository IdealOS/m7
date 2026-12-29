// The dialog that makes or changes a computed column.

import { button, dialog, hstack, label, signal, textField, untrack, vstack, type UiNode } from "@idealos/sdk";
import { columnKey, columnTitle, computedText, computer, withColumn, type Column } from "./columns.ts";
import { FormulaError, parseFormula, USAGES } from "./formula.ts";
import type { Model } from "./model.ts";

export interface ComputedDialog {
  node: UiNode;
  /** Open it on a computed column, or to make one. */
  open: (column?: Column) => void;
}

export function computedDialog(m: Model): ComputedDialog {
  const [shown, setShown] = signal(false);
  const [old, setOld] = signal<Column | null>(null);
  const [title, setTitle] = signal("");
  const [formula, setFormula] = signal("");

  const problem = (): string => {
    try {
      const unknown = parseFormula(formula()).fields.find((p) => !m.fields().some((f) => f.path === p || f.path.startsWith(`${p}.`)));
      if (unknown !== undefined) return `${m.type()} has no field ${unknown}.`;
    } catch (e) {
      if (e instanceof FormulaError) return e.message;
      throw e;
    }
    if (!title().trim()) return "Give the column a name.";
    const taken = m.columns().some((c) => c !== old() && columnKey(c) === `=${title().trim()}`);
    return taken ? "Another computed column has that name." : "";
  };
  /** The formula worked out for the row the keyboard is on, or the first: a try before it's kept. */
  const tried = (): string => {
    const d = m.current()?.doc ?? m.docs()[0];
    if (!d) return "";
    const c = computer(formula())(d, Date.now());
    return "problem" in c ? "" : `For the ${m.current() ? "chosen" : "first"} row: ${computedText(c) || "nothing"}`;
  };

  const close = () => setShown(false);
  const save = () => {
    if (problem()) return;
    const column: Column = { title: title().trim(), formula: formula().trim() };
    const was = old();
    const columns = m.columns();
    m.setColumns(was ? columns.map((c) => (c === was ? { ...column, ...(was.width ? { width: was.width } : {}) } : c)) : withColumn(columns, column));
    if (was && m.sort()?.key === columnKey(was)) m.setSort({ key: columnKey(column), dir: m.sort()!.dir });
    close();
  };
  const remove = () => {
    const was = old();
    if (was && m.sort()?.key === columnKey(was)) m.setSort(undefined);
    m.setColumns(m.columns().filter((c) => c !== was));
    close();
  };

  const node = dialog(
    { hidden: () => !shown(), padding: 16, gap: 10, w: 480, onCancel: close },
    label({ text: () => (old() ? "Computed column" : "New computed column"), weight: "bold" }),
    textField({ placeholder: "Name", value: title, onChange: setTitle }),
    textField({ placeholder: "Formula, such as round(duration / 60, 1)", value: formula, onChange: setFormula, onSubmit: save, class: "formula" }),
    label({ text: () => problem() || tried(), color: () => (problem() && formula() ? "$danger" : "$muted"), size: 12 }),
    vstack(
      { gap: 4 },
      label({ text: () => `Fields: ${m.fields().map((f) => f.path).join(", ")}`, size: 12, color: "$muted" }),
      label({ text: `Functions: ${USAGES.join(", ")}`, size: 12, color: "$muted" }),
      label({ text: 'Join text with &, and compare with =, !=, < and >. Quote text: "like this".', size: 12, color: "$muted" }),
    ),
    hstack(
      { gap: 8, justify: "end" },
      button({ label: "Remove", class: "flat", hidden: () => old() === null, onClick: remove }),
      button({ label: "Cancel", onClick: close }),
      button({ label: () => (old() ? "Change" : "Add"), class: "primary", onClick: save }),
    ),
  );
  return {
    node,
    open: (column) => {
      untrack(() => {
        setOld(column ?? null);
        setTitle(column ? columnTitle(column) : "");
        setFormula(column && "formula" in column ? column.formula : "");
        setShown(true);
      });
    },
  };
}
