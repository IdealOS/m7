// What the rows shown have to be, over the grid: a line for each condition.

import { button, each, hstack, label, memo, onCleanup, select, textControl, textField, type UiNode, untrack, vstack } from "moxonkit";
import type { Grid } from "./grid.ts";
import { type Condition, type How, HOWS, wants } from "./table.ts";

/** How long typing pauses before the rows are looked at, in ms: there can be 10,000. */
const PAUSE = 150;

export interface FilterBar {
  node: UiNode;
  /** Filter by the column the keyboard's in. */
  add: () => void;
  /** Show every row. */
  clear: () => void;
}

export function filterBar(g: Grid): FilterBar {
  const fields = new Map<string, ReturnType<typeof textControl>>();
  const all = memo(() => g.filter()?.conditions ?? []);
  /** What's been typed that the rows haven't been looked at for. */
  let typed: { id: string; text: string; timer: ReturnType<typeof setTimeout> } | null = null;
  const forget = () => {
    if (typed) clearTimeout(typed.timer);
    typed = null;
  };
  onCleanup(forget);
  /** The conditions, with what's been typed. */
  const now = (): readonly Condition[] => {
    const last = typed;
    forget();
    const have = untrack(all);
    return last ? have.map((c) => (c.id === last.id ? { ...c, text: last.text } : c)) : have;
  };
  const type = (id: string, text: string) => {
    if (typed && typed.id !== id) g.setConditions(now());
    forget();
    typed = { id, text, timer: setTimeout(() => g.setConditions(now()), PAUSE) };
  };
  const done = () => {
    if (typed) g.setConditions(now());
    g.focus();
  };
  const change = (id: string, to: Partial<Condition>) => g.setConditions(now().map((c) => (c.id === id ? { ...c, ...to } : c)));
  const clear = () => {
    forget();
    g.setConditions([]);
    g.focus();
  };
  const drop = (id: string) => {
    g.setConditions(now().filter((c) => c.id !== id));
    g.focus();
  };
  const line = (id: string) => {
    const field = textControl();
    fields.set(id, field);
    onCleanup(() => fields.delete(id));
    const mine = memo(() => all().find((c) => c.id === id));
    return hstack(
      { gap: 8, align: "center" },
      label({ text: () => (all()[0]?.id === id ? "Show rows where" : "and"), w: 112, align: "right", class: "hint" }),
      label({ text: () => (mine() ? g.columnOf(mine()!) : ""), weight: "bold", truncate: true }),
      select({ w: 116, options: [...HOWS], value: () => mine()?.how ?? HOWS[0], onChange: (how) => change(id, { how: how as How }) }),
      textField({ w: 200, value: () => mine()?.text ?? "", placeholder: "Text, a number or a date", control: field, hidden: () => !wants(mine()?.how ?? HOWS[0]), onChange: (text) => type(id, text), onSubmit: done, onKey: (e) => e.key === "Escape" && done() }),
      button({ icon: "x", class: "flat", onClick: () => drop(id) }),
    );
  };
  const count = () => {
    const f = g.filter();
    return f ? `${(f.of - f.hidden.size).toLocaleString("en")} of ${f.of.toLocaleString("en")} rows` : "";
  };
  return {
    node: hstack(
      { gap: 8, padding: [6, 10], align: "end", class: "bar line-under", hidden: () => g.filter() === null },
      vstack({ gap: 4, grow: 1 }, each(() => all().map((c) => c.id), (id) => id, (id) => line(untrack(id)), { gap: 4 })),
      hstack(
        { gap: 8, align: "center" },
        label({ text: count, class: "hint" }),
        button({ label: "Check Again", onClick: () => (g.setConditions(now()), g.focus()) }),
        button({ label: "Show All Rows", onClick: clear }),
      ),
    ),
    add: () => {
      if (typed) g.setConditions(now());
      const id = g.narrow();
      if (id === null) return g.focus();
      fields.get(id)?.focus();
    },
    clear,
  };
}
