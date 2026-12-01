// The chosen window's nodes, one a row, indented by depth: choose one to edit
// it. A pencil marks nodes the Inspector has changed; nodes not drawn are muted.

import { hstack, icon, label, vstack, virtualList, type UiNode } from "@idealos/sdk";
import type { Store } from "./store.ts";

const ROW = 26;
const INDENT = 14;

export function treePane(s: Store): UiNode {
  const row = (i: number) => s.rows()[i];
  return vstack(
    { grow: 1 },
    vstack(
      { padding: 16, hidden: () => s.rows().length > 0 },
      label({
        text: () => (s.windows().length === 0 ? "No other windows are open." : "This window has no nodes yet."),
        color: "$muted",
      }),
    ),
    virtualList(
      {
        count: () => s.rows().length,
        rowHeight: ROW,
        selectable: "single",
        grow: 1,
        hidden: () => s.rows().length === 0,
        selected: () => {
          const i = s.rows().findIndex((r) => r.id === s.selected());
          return i < 0 ? [] : [i];
        },
        onSelectionChange: (picked) => {
          const r = s.rows()[picked[0]];
          if (r) s.select(r.id);
        },
      },
      (i) =>
        hstack(
          { gap: 6, align: "center", padding: () => [0, 8, 0, 8 + (row(i)?.depth ?? 0) * INDENT] },
          label({
            text: () => row(i)?.text ?? "",
            truncate: true,
            grow: 1,
            color: () => (row(i)?.hidden ? "$muted" : "$text"),
          }),
          icon({ name: "pencil", size: 12, color: "$accent", hidden: () => !row(i)?.edited }),
        ),
    ),
  );
}
