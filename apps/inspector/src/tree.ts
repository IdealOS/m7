// The chosen window's nodes as a tree table: choose one to edit it, and open
// or close a node to show or hide what's inside it. A pencil marks nodes the
// Inspector has changed; nodes not drawn are muted. Nodes start open, the way
// the whole tree showed before, and stay as the user leaves them while the
// tree is fetched again; a node picked on screen has the nodes around it opened.

import { effect, hstack, icon, label, treeModel, treeTable, untrack, vstack, type UiNode } from "@idealos/sdk";
import type { Item } from "./model.ts";
import type { Store } from "./store.ts";

const ROW = 26;

const key = (n: Item) => String(n.id);

export function treePane(s: Store): UiNode {
  const tree = treeModel<Item>({
    roots: () => {
      const r = s.root();
      return r ? [r] : [];
    },
    key,
    hasChildren: (n) => n.children.length > 0,
    children: (n) => n.children,
  });

  // Nodes not seen before open as they come (a list growing a row, say); a
  // node the user closed stays closed. Another window starts afresh.
  let seen = new Set<string>();
  let seenWindow: number | undefined;
  effect(() => {
    const r = s.root();
    const w = s.window();
    untrack(() => {
      if (w !== seenWindow) {
        seenWindow = w;
        seen = new Set();
        tree.collapseAll();
      }
      const walk = (n: Item) => {
        const k = key(n);
        if (n.children.length > 0 && !seen.has(k)) {
          seen.add(k);
          tree.setOpen(k, true);
        }
        n.children.forEach(walk);
      };
      if (r) walk(r);
    });
  });
  // The chosen node (picked on screen, say) is shown: what it's inside of opens.
  effect(() => {
    const above = s.ancestors();
    untrack(() => above.forEach((id) => tree.setOpen(String(id), true)));
  });

  const muted = (n: () => Item | undefined) => (n()?.hidden ? "$muted" : "$text");
  return vstack(
    { grow: 1 },
    vstack(
      { padding: 16, hidden: () => s.root() !== null },
      label({
        text: () => (s.windows().length === 0 ? "No other windows are open." : "This window has no nodes yet."),
        color: "$muted",
      }),
    ),
    treeTable(
      {
        tree,
        rowHeight: ROW,
        grow: 1,
        hidden: () => s.root() === null,
        columns: [
          { key: "node", title: "Node", width: 200, grow: 1 },
          { key: "size", title: "Size", width: 90, align: "right" },
        ],
        selected: () => {
          const id = s.selected();
          return id === undefined ? undefined : String(id);
        },
        onSelect: (_, n) => {
          if (n) s.select(n.id);
        },
      },
      (n) => [
        hstack(
          { gap: 6, align: "center" },
          label({ text: () => n()?.text ?? "", truncate: true, grow: 1, color: () => muted(n) }),
          icon({ name: "pencil", size: 12, color: "$accent", hidden: () => !n()?.edited }),
        ),
        label({ text: () => n()?.size ?? "", align: "right", size: 12, color: "$muted", truncate: true }),
      ],
    ),
  );
}
