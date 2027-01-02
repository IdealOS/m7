// The library: a virtual grid of thumbnails, newest first, each month starting
// a row of its own with its name beside it. Only the rows near the window
// exist, since every image in a scroll view stays on the GPU whether it shows
// or not (10,000 thumbnails would be 3.5 GB).

import { each, eraseChoice, group, hstack, image, label, memo, rect, virtualList, vstack, type ListControl, type UiNode } from "moxonkit";
import type { Library } from "./library.ts";
import { columnsFor, rowOf, rowsByMonth, rowsInOrder, shownBlob, type Row } from "./photos.ts";

/** A tile's side, in pixels. */
export const TILE = 180;
export const GAP = 6;
/** The frame round a picked photo. */
const FRAME = 5;
/** The month's name beside its first row. */
export const GUTTER = 140;
export const PADDING = 16;

const VIEW = "View";
export const DELETE = "Delete";

/** What of the library the grid uses. */
export type GridLibrary = Pick<Library, "photos" | "open" | "album" | "picked" | "picking" | "togglePick" | "remove" | "askErase" | "synced">;

/** How many tiles fit across a window `width` wide. */
export const columns = (width: number) => columnsFor(width, TILE, GAP, GUTTER, PADDING);

/**
 * The grid, `cols` tiles across. When that changes, as the window is resized,
 * the list stays and only its rows' tiles are made again, in the same commit,
 * so no frame goes without them. `control` scrolls it; `onFirst` hears the
 * first photo shown as it scrolls, so the grid can scroll back to it at another
 * width.
 */
export function photoGrid(lib: GridLibrary, cols: () => number, control: ListControl, onFirst: (index: number) => void): UiNode {
  const rows = memo(() => rowsOf(lib, cols()));
  return virtualList(
    {
      count: () => rows().length,
      rowHeight: TILE + GAP,
      grow: 1,
      scrollKeys: true,
      control,
      onVisibleRows: (first) => onFirst(rows()[first]?.start ?? 0),
    },
    (r) => {
      const row = () => rows()[r];
      return each(() => [cols()], String, (n) =>
        hstack(
          { gap: GAP, padding: [GAP / 2, PADDING, GAP / 2, PADDING], align: "start" },
          label({ text: () => row()?.heading ?? "", w: GUTTER - GAP, class: "month", truncate: true }),
          ...Array.from({ length: n() }, (_, c) => {
            /** This slot's place in the library, or -1 past the row's end. */
            const at = () => {
              const rw = row();
              return rw && c < rw.count ? rw.start + c : -1;
            };
            const photo = () => lib.photos()[at()];
            const picked = () => lib.picked().has(photo()?.id ?? "");
            const inset = () => (picked() ? FRAME : 0);
            const side = () => TILE - 2 * inset();
            return each(
              () => {
                const p = photo();
                return p ? [p.thumb ?? shownBlob(p)] : [];
              },
              (hash) => hash,
              (hash) =>
                vstack(
                  {
                    w: TILE,
                    h: TILE,
                    onClick: () => {
                      const p = photo();
                      if (!p) return;
                      if (lib.picking()) lib.togglePick(p.id);
                      else lib.open(at());
                    },
                    contextMenu: () => [VIEW, DELETE, eraseChoice(lib.synced())],
                    onContextMenu: (what) => {
                      const p = photo();
                      if (!p) return;
                      // One of the picked ones stands for them all.
                      const these = picked() ? lib.photos().filter((x) => lib.picked().has(x.id)) : [p];
                      if (what === VIEW) lib.open(at());
                      else if (what === DELETE) lib.remove(these);
                      else lib.askErase(these);
                    },
                  },
                  group(
                    { w: TILE, h: TILE },
                    // A picked photo is drawn smaller, in a frame: an image covers a border over it.
                    rect({ x: 0, y: 0, w: TILE, h: TILE, radius: 4, color: "$accent", hidden: () => !picked() }),
                    // Thumbnails are upright; a photo turned in the viewer is turned here too.
                    image({ blob: hash(), x: inset, y: inset, w: side, h: side, fit: "cover", radius: 4, turn: () => photo()?.turn ?? 0 }),
                  ),
                ),
              { w: TILE, h: TILE, hidden: () => at() < 0 },
            );
          }),
        ),
      );
    },
  );
}

/** The grid's rows: the library by month, or an open album in its order. */
function rowsOf(lib: GridLibrary, cols: number): Row[] {
  return lib.album() ? rowsInOrder(lib.photos().length, cols) : rowsByMonth(lib.photos(), cols);
}

/** The row to scroll to so that photo `index` shows, in a grid `cols` across. */
export function rowFor(lib: GridLibrary, cols: number, index: number): number {
  return Math.max(0, rowOf(rowsOf(lib, cols), index));
}
