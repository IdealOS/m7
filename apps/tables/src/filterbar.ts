// The clauses that pick a table's rows: a field, how it compares, and a value.

import { button, each, hstack, label, select, smartLists, textField, type UiNode } from "@idealos/sdk";
import type { Model } from "./model.ts";

type Filter = smartLists.Filter;
const JOIN_W = 60;

export function addFilter(m: Model) {
  const at = m.current()?.column;
  // Filtering starts from the column the keyboard is on, as that's likely what for.
  const field = at && "field" in at && !at.field.startsWith("$") ? at.field : (m.fields().find((f) => !f.path.startsWith("$"))?.path ?? "");
  const f: Filter = { field, op: m.fieldAt(field).kind === "list" ? "has" : "=", value: "" };
  m.setFilters([...m.filters(), m.filters().length === 0 ? f : { ...f, join: "and" }]);
}

export function filterBar(m: Model): UiNode {
  const set = (i: number, change: Partial<Filter>) => m.setFilters(m.filters().map((f, j) => (j === i ? { ...f, ...change } : f)));
  const remove = (i: number) =>
    m.setFilters(m.filters().filter((_, j) => j !== i).map(({ join, ...f }, j) => (j === 0 ? f : { ...f, join: join ?? "and" })));
  const paths = () => m.fields().filter((f) => !f.path.startsWith("$")).map((f) => f.path);
  const row = (i: number) => {
    const f = (): Filter => m.filters()[i] ?? { field: "", op: "=", value: "" };
    return hstack(
      { gap: 6, align: "center" },
      label({ text: "Where", color: "$muted", w: JOIN_W, min_w: JOIN_W, hidden: () => i !== 0 }),
      select({ options: smartLists.JOINS, w: JOIN_W, min_w: JOIN_W, hidden: () => i === 0, value: () => f().join ?? "and", onChange: (v) => set(i, { join: v as smartLists.Join }) }),
      select({ options: paths, w: 160, value: () => f().field, onChange: (field) => set(i, { field }) }),
      select({ options: smartLists.OPS, w: 90, value: () => f().op, onChange: (v) => set(i, { op: v as smartLists.Op }) }),
      textField({ placeholder: "Value", w: 220, hidden: () => f().op === "exists", value: () => f().value, onChange: (value) => set(i, { value }) }),
      button({ icon: "x", class: "flat", onClick: () => remove(i) }),
    );
  };
  return each(() => m.filters().map((_, i) => i), String, (i) => row(i()), { gap: 6, hidden: () => m.filters().length === 0 });
}
