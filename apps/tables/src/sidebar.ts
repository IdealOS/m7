// The sidebar: the smart lists that are of one type, and every type.

import { button, hstack, icon, label, smartLists, virtualList, vstack, type UiNode } from "@idealos/sdk";
import type { Model } from "./model.ts";

const ROW = 24;
/** The most smart lists shown before they scroll. */
const MAX_LISTS = 10;

const heading = (text: string) => label({ text, weight: "bold", size: 13, color: "$muted" });

export function sidebar(m: Model): UiNode {
  // A list that looks in every type has no one set of columns: it's Database's.
  const lists = () => m.saved.value().filter((q): q is smartLists.SavedQuery & { type: string } => q.type !== null);
  const typeAt = () => (m.listName() === null ? m.types().findIndex(([t]) => t === m.type()) : -1);
  const listAt = () => lists().findIndex((q) => q.name === m.listName());
  const one = (i: number) => (i < 0 ? [] : [i]);
  return vstack(
    { grow: 1, padding: 10, gap: 6 },
    vstack(
      { gap: 6, hidden: () => lists().length === 0 },
      heading("Smart lists"),
      virtualList(
        {
          count: () => lists().length,
          rowHeight: ROW,
          h: () => Math.min(lists().length, MAX_LISTS) * ROW,
          selectable: "single",
          selected: () => one(listAt()),
          onSelectionChange: ([i]) => {
            const q = lists()[i ?? -1];
            if (q && q.name !== m.listName()) void m.show(q.type, q);
          },
        },
        (i) =>
          hstack(
            { gap: 8, align: "center", padding: [0, 8] },
            icon({ name: "list-filter", size: 14, color: "$muted" }),
            label({ text: () => lists()[i]?.name ?? "", truncate: true, grow: 1 }),
          ),
      ),
    ),
    hstack({ align: "center" }, heading("Types"), hstack({ grow: 1 }), button({ icon: "refresh-cw", class: "flat", onClick: () => void m.loadTypes() })),
    virtualList(
      {
        count: () => m.types().length,
        rowHeight: ROW,
        grow: 1,
        selectable: "single",
        selected: () => one(typeAt()),
        onSelectionChange: ([i]) => {
          const t = m.types()[i ?? -1]?.[0];
          // The schemas say what its columns are: they come with the window.
          if (t && m.schemas() && i !== typeAt()) void m.show(t);
        },
      },
      (i) =>
        hstack(
          { gap: 8, align: "center", padding: [0, 8] },
          label({ text: () => m.types()[i]?.[0] ?? "", truncate: true, grow: 1 }),
          label({ text: () => String(m.types()[i]?.[1] ?? ""), size: 12, color: "$muted" }),
        ),
    ),
  );
}
