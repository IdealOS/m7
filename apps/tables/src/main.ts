// Tables: any type of document as a table. Sort it, filter it, choose its
// columns, add computed ones, edit cells, and keep it all as a smart list, which
// Database shows too.
//
// It may read every type. To change one it asks, the first time a cell of that
// type is edited.

import { button, countText, hstack, label, menu, openWindow, split, textField, vstack, type UiNode } from "@idealos/sdk";
import { columnKey, columnTitle, fieldTitle, MAX_COLUMNS, withColumn } from "./columns.ts";
import { computedDialog, type ComputedDialog } from "./computed.ts";
import { addFilter, filterBar } from "./filterbar.ts";
import { grid } from "./grid.ts";
import { createModel, MAX_ROWS, type Model } from "./model.ts";
import { sidebar } from "./sidebar.ts";
import style from "./style.css";

const NEW_COMPUTED = "Add a computed column…";

/** The menu of columns: a check for each shown, computed ones to change, and a new one. */
function columnsMenu(m: Model, computed: ComputedDialog): UiNode {
  const items = (): { text: string; run: () => void }[] => [
    { text: NEW_COMPUTED, run: () => computed.open() },
    ...m.columns().flatMap((c) => ("formula" in c ? [{ text: `ƒ  ${columnTitle(c)}…`, run: () => computed.open(c) }] : [])),
    ...m.fields().map((f) => {
      const on = m.columns().some((c) => columnKey(c) === f.path);
      return { text: `${on ? "✓" : "    "}  ${fieldTitle(f.path)}`, run: () => toggle(f.path, on) };
    }),
  ];
  const toggle = (path: string, on: boolean) => {
    if (!on && m.columns().length >= MAX_COLUMNS) return m.setMessage(`A table has at most ${MAX_COLUMNS} columns.`);
    if (on && m.columns().length === 1) return m.setMessage("A table needs a column.");
    if (on && m.sort()?.key === path) m.setSort(undefined);
    m.setColumns(on ? m.columns().filter((c) => columnKey(c) !== path) : withColumn(m.columns(), { field: path }));
  };
  return menu({ label: "Columns", icon: "columns-3", options: () => items().map((i) => i.text), onChoose: (t) => items().find((i) => i.text === t)?.run() });
}

function header(m: Model, computed: ComputedDialog): UiNode {
  return vstack(
    { padding: 10, gap: 8, hidden: () => m.type() === null },
    hstack(
      { gap: 8, align: "center" },
      label({ text: () => m.type() ?? "", weight: "bold", size: 16 }),
      hstack({ grow: 1 }),
      button({ label: "Filter", icon: "list-filter", onClick: () => addFilter(m) }),
      columnsMenu(m, computed),
      textField({ placeholder: "Smart list name", w: 180, value: m.name, onChange: m.setName, onSubmit: m.save }),
      button({ label: "Save", icon: "save", class: "primary", onClick: m.save }),
      button({ icon: "trash-2", class: "flat", hidden: () => m.listName() === null, onClick: m.removeList }),
    ),
    filterBar(m),
  );
}

/** How many rows there are, and what there is to say of the last thing done. */
function status(m: Model): UiNode {
  const count = () => {
    const n = m.docs().length;
    if (m.type() === null || m.loading()) return "";
    return n === MAX_ROWS ? `The first ${countText(n, "row", "rows")}: filter to see others` : countText(n, "row", "rows");
  };
  return hstack(
    { padding: [6, 10], gap: 12, align: "center" },
    label({ text: count, size: 12, color: "$muted" }),
    label({ text: m.message, size: 12, truncate: true, grow: 1 }),
  );
}

let model: Model | undefined;

await openWindow(
  {
    title: "Tables",
    width: 1080,
    height: 640,
    style,
    actions: () => [
      { id: "undo", enabled: model?.edits.canUndo() ?? false, run: () => model?.edits.undo() },
      { id: "redo", enabled: model?.edits.canRedo() ?? false, run: () => model?.edits.redo() },
      { id: "save", label: "Save Smart List", enabled: (model?.type() ?? null) !== null, run: () => model?.save() },
    ],
    menu: [{ action: "undo" }, { action: "redo" }, { action: "save" }],
  },
  () => {
    model = createModel();
    const computed = computedDialog(model);
    return vstack({ grow: 1 }, split({ ratio: 0.2, grow: 1 }, sidebar(model), vstack({ grow: 1 }, header(model, computed), grid(model), status(model))), computed.node);
  },
);
