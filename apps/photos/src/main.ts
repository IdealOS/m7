// Photos: the pictures importd has brought in, newest first.
//
// The window is a grid of thumbnails in sections by month (grid.ts), from one
// live query of every `Image` (library.ts), so photos imported or changed
// anywhere show at once. Clicking one, or View, opens it full-window
// (viewer.ts): the arrow keys step through, Escape goes back, and there it can
// be made a favourite, captioned or deleted, with Undo for ten seconds, or
// deleted for good, files and all, once the user agrees. A
// camera's card plugged in is offered over the grid (cardbar.ts).
//
// Albums (albums.ts) gather photos by hand. The toolbar's first menu shows
// every photo or one album, in its own order. Select picks photos with clicks,
// to add to an album, or in an album to move earlier or later, take out, or
// make its cover. Every change to an album has Undo, as a delete does.

import style from "./style.css";
import { button, effect, eraseChoice, eraseDialog, hstack, label, listControl, memo, menu, openWindow, select, signal, toggle, toolbar, untrack, vstack } from "moxonkit";
import { albumDialog, type AlbumDraft } from "./albumdialog.ts";
import { addOptions, NEW_ALBUM } from "./albums.ts";
import { cardBar } from "./cardbar.ts";
import { columns, DELETE, photoGrid, rowFor } from "./grid.ts";
import { createLibrary, type Library } from "./library.ts";
import { photoCount } from "./photos.ts";
import { viewer } from "./viewer.ts";

/** What all photos is called in the album menu. */
const ALL = "All photos";

const [size, setSize] = signal({ width: 1180, height: 760 });

const win = await openWindow({ title: "Photos", width: 1180, height: 760, style, menu: [{ action: "print" }] }, () => {
  const lib = createLibrary();
  const grid = listControl();
  const cols = memo(() => columns(size().width));
  // The first photo shown, so the grid keeps to it at a new width.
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
  const photos = photoGrid(lib, cols, grid, (index) => (first = index));
  // At a new number of columns the photo that was first moves to another row:
  // scroll to it, in the same commit as the rows change.
  effect(() => {
    const c = cols();
    untrack(() => grid.scrollTo(rowFor(lib, c, first)));
  });
  const [draft, setDraft] = signal<AlbumDraft | null>(null);
  const saveDraft = (d: AlbumDraft) => {
    setDraft(null);
    if (d.kind === "new") void lib.createAlbum(d.name, d.photos);
    else {
      const a = lib.albums().find((x) => x.id === d.id);
      if (a) lib.renameAlbum(a, d.name);
    }
  };
  const picked = () => [...lib.picked()];
  const empty = () => lib.ready() && lib.photos().length === 0;
  return vstack(
    { grow: 1, gap: 0 },
    toolbar(
      { align: "center" },
      ...albumTools(lib, setDraft, picked),
      label({ text: () => (lib.ready() ? photoCount(lib.photos().length) : "Loading…"), color: "$muted", grow: 1 }),
      button({ icon: "maximize-2", label: "View", onClick: open, hidden: () => lib.photos().length === 0 }),
    ),
    cardBar(),
    vstack(
      { padding: 40, hidden: () => !empty() || lib.album() !== undefined },
      label({ text: "No photos yet. Plug in a camera's card, or import some with Files: they'll show here by the date they were taken.", color: "$muted", align: "center" }),
    ),
    vstack(
      { padding: 40, hidden: () => !empty() || lib.album() === undefined },
      label({ text: "No photos in this album yet. Pick some in All photos with Select, then Add to album.", color: "$muted", align: "center" }),
    ),
    vstack({ grow: 1, hidden: () => lib.photos().length === 0 }, photos),
    hstack(
      { gap: 8, padding: [6, 16], align: "center", hidden: () => lib.undoable() === null && lib.problem() === "" },
      label({ text: () => lib.problem() || lib.undoable() || "", class: () => (lib.problem() ? "err" : ""), grow: 1, truncate: true }),
      button({ label: "Undo", onClick: () => lib.undo(), hidden: () => lib.undoable() === null }),
    ),
    viewer(lib, size),
    albumDialog({ draft, setDraft, save: saveDraft }),
    eraseDialog({ erasing: lib.erasing, close: lib.stopErasing, onErase: lib.letGo }),
  );
});

/**
 * The toolbar's album controls: which album is shown, New album, Select, and
 * what can be done with the photos picked (add them to an album; in an album,
 * move them, take them out or make one the cover), and renaming or deleting
 * the album shown.
 */
function albumTools(lib: Library, setDraft: (d: AlbumDraft) => void, picked: () => string[]) {
  const inAlbum = () => lib.album() !== undefined;
  const none = () => lib.picked().size === 0;
  const withAlbum = (f: (a: NonNullable<ReturnType<Library["album"]>>) => void) => () => {
    const a = lib.album();
    if (a) f(a);
  };
  return [
    select({
      icon: "images",
      options: () => [ALL, ...lib.albums().map((a) => a.name)],
      value: () => lib.album()?.name ?? ALL,
      onChange: (name) => lib.openAlbum(lib.albums().find((a) => a.name === name)?.id ?? null),
      w: 200,
    }),
    button({
      icon: "folder-plus",
      label: "New album",
      hidden: inAlbum,
      onClick: () => setDraft({ kind: "new", name: "New album", photos: picked() }),
    }),
    toggle({ label: "Select", checked: lib.picking, onChange: (on) => lib.setPicking(on), hidden: () => lib.photos().length === 0 }),
    menu({
      icon: "plus",
      label: "Add to album",
      hidden: () => none() || inAlbum(),
      options: () => addOptions(lib.albums()),
      onChoose: (name) => {
        if (name === NEW_ALBUM) setDraft({ kind: "new", name: "New album", photos: picked() });
        else {
          const a = lib.albums().find((x) => x.name === name);
          if (a) lib.addTo(a, picked());
          lib.setPicking(false);
        }
      },
    }),
    button({ icon: "arrow-left", label: "Earlier", hidden: () => none() || !inAlbum(), onClick: withAlbum((a) => lib.move(a, picked(), -1)) }),
    button({ icon: "arrow-right", label: "Later", hidden: () => none() || !inAlbum(), onClick: withAlbum((a) => lib.move(a, picked(), 1)) }),
    button({
      icon: "image",
      label: "Make cover",
      hidden: () => lib.picked().size !== 1 || !inAlbum(),
      onClick: withAlbum((a) => lib.setCover(a, picked()[0]!)),
    }),
    button({ icon: "minus", label: "Take out", hidden: () => none() || !inAlbum(), onClick: withAlbum((a) => lib.removeFrom(a, picked())) }),
    menu({
      icon: "trash-2",
      label: DELETE,
      hidden: none,
      options: () => [DELETE, eraseChoice(lib.synced())],
      onChoose: (what) => {
        const these = lib.photos().filter((p) => lib.picked().has(p.id));
        if (what === DELETE) lib.remove(these);
        else lib.askErase(these);
      },
    }),
    menu({
      icon: "ellipsis",
      options: ["Rename album…", "Delete album"],
      hidden: () => !inAlbum(),
      onChoose: (what) => {
        const a = lib.album();
        if (!a) return;
        if (what === "Delete album") lib.deleteAlbum(a);
        else setDraft({ kind: "rename", id: a.id, name: a.name });
      },
    }),
  ];
}

effect(() => setSize(win.size()));
