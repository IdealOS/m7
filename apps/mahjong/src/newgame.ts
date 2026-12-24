// The New Game dialog: pick a layout from the list, see its shape and what it's
// like, and Play deals it. It opens on the layout being played, so Play alone
// deals another of the same.

import { button, countText, dialog, group, hstack, label, layers, rect, signal, virtualList, vstack, type UiNode } from "@idealos/sdk";

import { type Layout, LAYOUTS } from "./layouts.ts";

/** A row of the list of layouts, in px. */
const ROW = 34;
/** The preview's size. */
const PREVIEW = { w: 300, h: 170 };

export interface NewGameDialog {
  /** Show it, on `layout` (what's on the table). */
  open(layout: Layout): void;
  readonly node: UiNode;
}

/** Where the preview draws each tile of `layout`: a small block per spot, higher layers lighter. */
function preview(layout: Layout) {
  const xs = layout.spots.map((s) => s.x);
  const ys = layout.spots.map((s) => s.y);
  const minX = Math.min(...xs);
  const minY = Math.min(...ys);
  const across = (Math.max(...xs) + 2 - minX) / 2;
  const down = (Math.max(...ys) + 2 - minY) / 2;
  const top = Math.max(...layout.spots.map((s) => s.z));
  const w = Math.min((PREVIEW.w - 20) / (across + 0.2 * top), (PREVIEW.h - 20) / ((down + 0.2 * top) * 1.33));
  const h = w * 1.33;
  const left = (PREVIEW.w - across * w) / 2 + (top * w * 0.2) / 2;
  const up = (PREVIEW.h - down * h) / 2 + (top * w * 0.2) / 2;
  return layout.spots
    .map((s, i) => ({ s, i }))
    .sort((a, b) => a.s.z - b.s.z || a.s.x - b.s.x || a.s.y - b.s.y)
    .map(({ s, i }) => ({
      key: `${layout.id}:${i}`,
      x: Math.round(left + ((s.x - minX) / 2) * w - s.z * w * 0.2),
      y: Math.round(up + ((s.y - minY) / 2) * h - s.z * w * 0.2),
      w: Math.max(2, Math.round(w) - 1),
      h: Math.max(2, Math.round(h) - 1),
      // Lighter with each layer up.
      color: ["#efe6cf", "#f4ecd9", "#f8f2e3", "#fbf7ec", "#ffffff"][Math.min(s.z, 4)],
    }));
}

/** The dialog; `play` is told the layout chosen when Play is pressed. */
export function newGameDialog(play: (layout: Layout) => void): NewGameDialog {
  const [shown, setShown] = signal(false);
  const [chosen, setChosen] = signal<Layout>(LAYOUTS[0]);
  const close = () => setShown(false);
  const go = () => {
    close();
    play(chosen());
  };

  const row = (i: number) => hstack({ align: "center", padding: [0, 10] }, label({ text: LAYOUTS[i]?.name ?? "", truncate: true, grow: 1 }));

  const node = dialog(
    { hidden: () => !shown(), gap: 14, padding: 22, w: 580, onCancel: close },
    label({ text: "New Game", size: 20, weight: "bold" }),
    hstack(
      { gap: 18, align: "start" },
      vstack(
        { w: 180 },
        virtualList(
          {
            count: LAYOUTS.length,
            rowHeight: ROW,
            grow: 1,
            h: ROW * LAYOUTS.length,
            selectable: "single",
            selected: () => [LAYOUTS.indexOf(chosen())],
            onSelectionChange: (rows) => {
              const l = LAYOUTS[rows[0] ?? -1];
              if (l) setChosen(l);
            },
            onActivate: (i) => {
              const l = LAYOUTS[i];
              if (l) {
                setChosen(l);
                go();
              }
            },
          },
          row,
        ),
      ),
      vstack(
        { grow: 1, gap: 10 },
        label({ text: () => chosen().name, size: 17, weight: "bold" }),
        group(
          { w: PREVIEW.w, h: PREVIEW.h },
          rect({ w: PREVIEW.w, h: PREVIEW.h, radius: 6, color: "$table", gradient: "$table-end" }),
          layers(
            () => preview(chosen()),
            (t) => t.key,
            (t) => rect({ x: () => t().x, y: () => t().y, w: () => t().w, h: () => t().h, radius: 2, color: () => t().color, border_color: "#00000055", border_width: 1 }),
          ),
        ),
        label({ text: () => chosen().summary }),
        label({ color: "$muted", text: () => countText(chosen().spots.length, "tile", "tiles") }),
      ),
    ),
    hstack({ gap: 8, justify: "end" }, button({ label: "Cancel", onClick: close }), button({ label: "Play", class: "primary", onClick: go })),
  );

  return {
    open(layout) {
      setChosen(layout);
      setShown(true);
    },
    node,
  };
}
