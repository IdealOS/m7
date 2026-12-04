// What the last Save or Preview did, under the tree and props: a sentence for
// the whole, then a line for each changed prop, saved or not and why, until it's
// dismissed (or another window is chosen).

import { button, each, hstack, icon, label, vstack, type UiNode } from "@idealos/sdk";
import { saveLine, saveSummary } from "./model.ts";
import type { Store } from "./store.ts";

export function saveReport(s: Store): UiNode {
  const items = () => s.saved()?.items ?? [];
  return vstack(
    { padding: [6, 10], gap: 4, hidden: () => s.saved() === null },
    hstack(
      { gap: 8, align: "center" },
      label({
        text: () => {
          const r = s.saved();
          return r ? saveSummary(r) : "";
        },
        weight: "bold",
        truncate: true,
        grow: 1,
      }),
      button({ icon: "x", onClick: s.dismissSaved }),
    ),
    // Keyed by place in the report: a new report makes its lines afresh.
    each(
      () => items().map((_, i) => `${i}`),
      (k) => k,
      (k) => {
        const item = () => items()[Number(k())];
        return hstack(
          { gap: 6, align: "center" },
          icon({
            name: () => (item()?.saved ? "check" : "circle-alert"),
            size: 14,
            color: () => (item()?.saved ? "$accent" : "$danger"),
          }),
          label({ text: () => (item() ? saveLine(item()) : ""), size: 12, truncate: true, grow: 1 }),
        );
      },
      { gap: 2 },
    ),
  );
}
