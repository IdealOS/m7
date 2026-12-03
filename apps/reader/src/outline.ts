// The document's table of contents beside its pages: a list of its entries,
// indented by depth; picking one goes to its page.

import { hstack, label, virtualList, vstack, type UiNode } from "@idealos/sdk";
import { entryAt, type Entry } from "./contents.ts";

export const SIDEBAR_WIDTH = 240;
/** How far each level of the outline is indented. */
const INDENT = 14;
/** Each entry's height. */
const ROW = 28;

export interface OutlineProps {
  entries: Entry[];
  shown: () => boolean;
  /** The page showing, from 1: the entry it's under is selected. */
  page: () => number;
  onGo: (page: number) => void;
}

export function outline(p: OutlineProps): UiNode {
  const selected = () => {
    const at = entryAt(p.entries, p.page());
    return at === undefined ? [] : [at];
  };
  return vstack(
    { w: SIDEBAR_WIDTH, padding: [10, 0], gap: 6, class: "sidebar", hidden: () => !p.shown() },
    vstack({ padding: [0, 8] }, label({ text: "Contents", size: 12, color: "$muted", weight: "bold" })),
    // A list that picks one thing: the compositor moves the selection with
    // clicks and arrows, and reports each pick, the one chosen already too.
    virtualList(
      {
        count: p.entries.length,
        rowHeight: ROW,
        selectable: "single",
        selected,
        grow: 1,
        onSelectionChange: ([row]) => {
          const page = row === undefined ? undefined : p.entries[row]?.page;
          if (page !== undefined) p.onGo(page);
        },
      },
      (i) => entry(p.entries[i]),
    ),
  );
}

/** One entry, indented by its depth; one that goes nowhere is greyed. */
function entry(e: Entry): UiNode {
  const indent = 10 + e.depth * INDENT;
  return hstack(
    { w: "fill", h: ROW, padding: [0, 8, 0, indent], align: "center" },
    label({ text: e.title, truncate: true, grow: 1, class: e.page === undefined ? "nowhere" : "" }),
  );
}
