// Inspector: see any app's window as a tree of nodes, and change how they look
// while it runs (a label's text, a button's icon, padding, colours), the way a
// browser's developer tools edit a page. Pick finds a node by clicking it on
// screen, and an icon prop has a picker of every icon there is. Changes live in
// the compositor, over the app's own values, until they're reset; the app's
// source isn't touched.
//
// It takes the `inspect` capability: the compositor's inspect_* methods show
// what's in every window, so other apps may not use them.

import { button, hstack, onCleanup, openWindow, select, split, toolbar, vstack } from "@idealos/sdk";
import { iconPicker } from "./iconPicker.ts";
import { windowName } from "./model.ts";
import { propsPane } from "./props.ts";
import { createStore } from "./store.ts";
import { treePane } from "./tree.ts";

/** How often the tree is fetched again, to follow the app as it changes. */
const REFRESH_EVERY = 1000;

const s = createStore();

const win = await openWindow({ title: "Inspector", width: 900, height: 600 }, () => {
  const timer = setInterval(() => void s.refresh(), REFRESH_EVERY);
  void s.refresh();
  // Fetching stops when the window closes, with its effects.
  onCleanup(() => clearInterval(timer));
  const icons = iconPicker(s);
  return vstack(
    { grow: 1 },
    toolbar(
      { gap: 8, padding: [6, 10], align: "center" },
      select({
        icon: "app-window",
        options: () => s.windows().map(windowName),
        value: () => {
          const w = s.windows().find((x) => x.window === s.window());
          return w ? windowName(w) : "No windows";
        },
        onChange: (name) => s.chooseWindow(s.windows().find((w) => windowName(w) === name)?.window),
        w: 340,
      }),
      button({
        icon: () => (s.picking() ? "x" : "mouse-pointer-click"),
        label: () => (s.picking() ? "Cancel pick" : "Pick"),
        onClick: s.togglePick,
      }),
      button({ icon: "refresh-cw", label: "Refresh", onClick: () => void s.refresh() }),
      hstack({ grow: 1 }),
      button({ icon: "undo-2", label: "Reset all", onClick: () => void s.resetAll() }),
    ),
    split({ ratio: 0.45, grow: 1 }, treePane(s), propsPane(s, icons.open)),
    icons.view,
  );
});
s.setOwn(win.id);
