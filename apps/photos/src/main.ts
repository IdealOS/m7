// Photos: the pictures importd has brought in, newest first.
//
// The window is a grid of thumbnails in sections by month (grid.ts), from one
// live query of every `Image` (library.ts), so photos imported or changed
// anywhere show at once. Clicking one, or View, opens it full-window
// (viewer.ts): the arrow keys step through, Escape goes back, and there it can
// be made a favourite, captioned or deleted, with Undo for ten seconds.

import style from "./style.css";
import { button, each, effect, hstack, label, listControl, memo, openWindow, signal, toolbar, vstack } from "@idealos/sdk";
import { columns, photoGrid, rowFor } from "./grid.ts";
import { createLibrary } from "./library.ts";
import { countText } from "./photos.ts";
import { viewer } from "./viewer.ts";

const [size, setSize] = signal({ width: 1180, height: 760 });

const win = await openWindow({ title: "Photos", width: 1180, height: 760, style }, () => {
  const lib = createLibrary();
  const grid = listControl();
  const cols = memo(() => columns(size().width));
  // The first photo shown, so a grid made again at a new width keeps to it.
  let first = 0;
  const open = () => {
    if (lib.photos().length > 0) lib.open(0);
  };
  // Back from the viewer, the grid shows the photo that was open.
  let wasOpen = -1;
  effect(() => {
    const at = lib.viewing();
    if (at < 0 && wasOpen >= 0) grid.scrollTo(rowFor(lib, cols(), Math.min(wasOpen, lib.photos().length - 1)));
    wasOpen = at;
  });
  return vstack(
    { grow: 1, gap: 0 },
    toolbar(
      { align: "center" },
      label({ text: () => (lib.ready() ? countText(lib.photos().length) : "Loading…"), color: "$muted", grow: 1 }),
      button({ icon: "maximize-2", label: "View", onClick: open, hidden: () => lib.photos().length === 0 }),
    ),
    vstack(
      { padding: 40, hidden: () => !lib.ready() || lib.photos().length > 0 },
      label({ text: "No photos yet. Import some with Files: they'll show here by the date they were taken.", color: "$muted", align: "center" }),
    ),
    // Made again when the number of columns changes, scrolled to where it was.
    each(
      () => [cols()],
      (c) => String(c),
      (c) => {
        const made = photoGrid(lib, c(), grid, (index) => (first = index));
        // After making it, so that the control scrolls the new grid, not the old.
        grid.scrollTo(rowFor(lib, c(), first));
        return made;
      },
      { grow: 1, hidden: () => lib.photos().length === 0 },
    ),
    hstack(
      { gap: 8, padding: [6, 16], align: "center", hidden: () => lib.undoable() === null && lib.problem() === "" },
      label({ text: () => lib.problem() || lib.undoable() || "", class: () => (lib.problem() ? "err" : ""), grow: 1, truncate: true }),
      button({ label: "Undo", onClick: () => lib.undo(), hidden: () => lib.undoable() === null }),
    ),
    viewer(lib, size),
  );
});

effect(() => setSize(win.size()));
