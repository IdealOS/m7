// The table: a row a document, a cell a field. The arrows move from cell to cell;
// Return, or a click on the cell the keyboard is on, edits it.

import { each, hstack, icon, label, listControl, listStatus, nextSort, select, setClipboard, table, textControl, textField, vstack, type Doc, type UiNode } from "@idealos/sdk";
import { columnKey, columnTitle, valueAt, type Column, type Kind } from "./columns.ts";
import type { Model } from "./model.ts";

const ROW = 28;
const WIDTHS: Record<Kind, number> = { text: 160, number: 90, flag: 80, list: 160, time: 200, other: 110 };

/** The box a cell is edited in: its field's choices, or its text. */
function cellEditor(m: Model, column: Column, done: () => void): UiNode {
  const options = "field" in column ? m.fieldAt(column.field).options : undefined;
  if (options) {
    return select({ options, value: () => m.draft() ?? "", w: "fill", onChange: (v) => m.commit(v) && done() });
  }
  const box = textControl();
  // Once it's in the window: typing replaces what was there, as in a spreadsheet.
  setTimeout(() => box.focusAll(), 0);
  return textField({ control: box, w: "fill", value: () => m.draft() ?? "", onChange: m.setDraft, onSubmit: (v) => m.commit(v) && done() });
}

export function grid(m: Model): UiNode {
  const list = listControl();
  const isAt = (d: Doc | undefined, c: Column) => {
    const at = m.cell();
    return d !== undefined && at?.doc === d.id && at.column === columnKey(c);
  };
  const kind = (c: Column): Kind => ("field" in c ? m.fieldAt(c.field).kind : "text");
  // A computed column goes by its first cell: numbers line up on the right.
  const isNumber = (c: Column) => {
    if ("field" in c) return kind(c) === "number";
    const first = m.docs()[0];
    const made = first && m.computed(first, columnKey(c));
    return made !== undefined && "value" in made && typeof made.value === "number";
  };
  const alignment = (c: Column) => (isNumber(c) ? "right" : "left");

  const cell = (d: () => Doc | undefined, c: Column, row: number): UiNode => {
    const editing = () => m.draft() !== null && isAt(d(), c);
    const wrong = () => "formula" in c && d() !== undefined && "problem" in m.computed(d()!, columnKey(c));
    const shown =
      kind(c) === "flag" && "field" in c
        ? icon({ name: () => (d() && valueAt(d()!, c.field) === true ? "square-check" : "square"), size: 15, color: "$muted", hidden: () => !d() })
        : label({
            text: () => (d() ? m.text(d()!, c) : ""),
            truncate: true,
            grow: 1,
            align: () => alignment(c),
            color: () => (wrong() ? "$danger" : "field" in c ? "$text" : "$muted"),
            hidden: editing,
          });
    return hstack(
      {
        class: () => (isAt(d(), c) ? "cell-at" : "cell"),
        align: "center",
        h: "fill",
        onClick: () => {
          if (editing()) return;
          const again = isAt(d(), c);
          // An edit under way is finished first; one that can't be stays open.
          if (!m.commit()) return;
          m.place(row, columnKey(c));
          list.focus();
          if (again) m.edit();
        },
      },
      shown,
      each(() => (editing() ? ["editor"] : []), String, () => cellEditor(m, c, () => list.focus()), { grow: 1, hidden: () => !editing() }),
    );
  };

  /** The table for the columns as they are: another set of them makes another table. */
  const tableOf = (columns: readonly Column[]) =>
    table(
      {
        control: list,
        // The cell stands out, not the row: a soft shade under a whole row of values.
        style: ".list-row:selected { background: var(--selection); color: var(--text); }",
        count: () => m.docs().length,
        rowHeight: ROW,
        striped: true,
        grow: 1,
        columns: () =>
          m.columns().map((c) => ({ key: columnKey(c), title: columnTitle(c), width: c.width ?? WIDTHS[kind(c)], align: alignment(c), sortable: true })),
        sort: m.sort,
        onSort: (key) => m.setSort(nextSort(m.sort(), key)),
        onColumnsChange: (widths) =>
          m.setColumns(m.columns().map((c) => ({ ...c, width: Math.round(widths[columnKey(c)] ?? c.width ?? WIDTHS[kind(c)]) }))),
        selectable: "single",
        selected: () => {
          const at = m.current();
          return at ? [at.row] : [];
        },
        onSelectionChange: ([row]) => row !== undefined && m.commit() && m.place(row),
        onActivate: () => m.edit(),
        // Left and Right go from cell to cell, which a list leaves to a tree's app.
        tree: true,
        onExpand: (row, right) => {
          const keys = m.columns().map(columnKey);
          const next = keys[keys.indexOf(m.cell()?.column ?? "") + (right ? 1 : -1)];
          if (next) m.place(row, next);
        },
        onCopy: () => copy(),
        contextMenu: ["Open", "Copy value"],
        onContextMenu: (item) => (item === "Open" ? m.openDoc() : copy()),
      },
      (i) => {
        const d = () => m.docs()[i];
        return hstack({ align: "stretch" }, ...columns.map((c) => cell(d, c, i)));
      },
    );
  const copy = () => {
    const at = m.current();
    if (at) void setClipboard(m.text(at.doc, at.column));
  };

  // A column's formula is part of its key, so its cells are made again with it.
  const made = () => (m.type() === null ? [] : [{ key: JSON.stringify([m.type(), m.columns().map(({ width, ...c }) => c)]), columns: m.columns() }]);
  return vstack(
    {
      grow: 1,
      // Escape leaves the cell as it was.
      onKey: (e) => {
        if (e.key !== "Escape" || m.draft() === null) return;
        m.setDraft(null);
        m.setMessage("");
        list.focus();
      },
    },
    listStatus({
      loading: m.loading,
      empty: () => (m.type() === null ? "Pick a type to see its documents as a table." : m.docs().length > 0 ? "" : "Nothing matches."),
      padding: 10,
    }),
    each(made, (t) => t.key, (t) => tableOf(t().columns), { grow: 1, hidden: () => m.type() === null }),
  );
}
