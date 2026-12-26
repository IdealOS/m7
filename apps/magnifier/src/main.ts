// Magnifier: a window that stays over the others and shows what's under it,
// enlarged, every pixel a hard-edged square. Drag it over what you want to see.
//
// The compositor draws the enlarged picture (the `magnifier` node); this app never
// sees the screen's pixels. What's right under the middle is in the middle.

import { button, hstack, label, magnifier, openWindow, signal, vstack, windowsKept } from "@idealos/sdk";
import { keptZoom, step } from "./zoom.ts";

const kept = await windowsKept();
const [zoom, setZoom] = signal(keptZoom(kept[0]));

await openWindow({ title: "Magnifier", width: 320, height: 280, onTop: true, keep: zoom }, () =>
  vstack(
    { grow: 1, align: "stretch" },
    magnifier({ zoom, grow: 1 }),
    hstack(
      { padding: [6, 10], gap: 8, align: "center", justify: "center" },
      button({ icon: "minus", onClick: () => setZoom(step(zoom(), -1)) }),
      label({ text: () => `${zoom()}×`, w: 40, align: "center" }),
      button({ icon: "plus", onClick: () => setZoom(step(zoom(), 1)) }),
    ),
  ),
);
