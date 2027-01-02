// One photo, full-window: a dialog over the library, which takes the window's
// input while it's open. Its first control is a slider through the library,
// so it has the keyboard as the viewer opens: the arrow keys step through the
// photos (Page Up and Down by ten), and Escape goes back to the grid. An info
// panel beside the photo gives its date, camera, size and position, and its
// caption, which edits the document as it's typed.

import {
  button,
  dialog,
  each,
  eraseChoice,
  group,
  hstack,
  image,
  label,
  menu,
  opens,
  printing,
  progressBar,
  setClipboard,
  signal,
  slider,
  textField,
  toggle,
  toolbar,
  vstack,
  type UiNode,
} from "moxonkit";
import { addOptions, NEW_ALBUM } from "./albums.ts";
import { setAsBackground, type Library } from "./library.ts";
import { clipItem, positionText, shownBlob, sizeText, takenText, type Photo } from "./photos.ts";

/** The toolbar's height, which the photo leaves room for. */
const BAR = 48;
/** The line that says what went wrong. */
const PROBLEM = 32;
/** The app that crops photos and draws on them. */
const EDITOR = "org.moxon-os.markup";
/** The info panel's width. */
const INFO = 300;

/** One line of the info panel: what it is, and its value. */
function fact(name: string, value: () => string): UiNode {
  return vstack(
    { gap: 2 },
    label({ text: name, size: 12, color: "$muted" }),
    label({ text: value, size: 14 }),
  );
}

/** Whether the photo shown is drawn yet. */
type Shown = "loading" | "shown" | "failed";

/**
 * A photo at `w` by `h`. A big one takes a moment to read and decode, so its
 * thumbnail (already decoded for the grid) stands in, stretched and soft,
 * until the photo itself is drawn; `onState` hears when it is (the toolbar
 * says it's loading meanwhile).
 */
function stage(p: Photo, w: () => number, h: () => number, turn: () => number, onState: (s: Shown) => void): UiNode {
  const [state, setState] = signal<Shown>("loading");
  onState("loading");
  const thumb = p.thumb !== undefined && p.thumb !== shownBlob(p) ? p.thumb : null;
  const box = { x: 0, y: 0, w, h, fit: "contain" as const, turn };
  const told = (s: Shown) => {
    setState(s);
    onState(s);
  };
  return group(
    { w, h },
    image({ ...box, blob: shownBlob(p), onState: told }),
    ...(thumb ? [image({ ...box, blob: thumb, hidden: () => state() === "shown" })] : []),
  );
}

export function viewer(lib: Library, size: () => { width: number; height: number }): UiNode {
  const [info, setInfo] = signal(false);
  const [shown, setShown] = signal<Shown>("loading");
  // Which photo was last made the background, to say so in the menu.
  const [background, setBackground] = signal<string | null>(null);
  const backgroundChoice = () => (photo() !== undefined && shownBlob(photo()!) === background() ? "Background set" : "Set as background");
  // How many print jobs are shown over the photo.
  const [printRows, setPrintRows] = signal(0);
  const photo = () => lib.current();
  const count = () => lib.photos().length;
  const shownW = () => Math.max(1, size().width - (info() ? INFO : 0));
  // Something the toolbar's buttons couldn't do.
  const [problem, setProblem] = signal("");
  const shownH = () => Math.max(1, size().height - BAR - printRows() * printing.STATUS_ROW - (problem() ? PROBLEM : 0));
  // The photo shown, on the clipboard: from Copy, Command-C or the Edit menu.
  const copy = () => {
    const p = photo();
    const item = p && clipItem(p);
    if (item) setClipboard(item).catch((e: unknown) => console.error(`copy: ${e instanceof Error ? e.message : String(e)}`));
  };
  const turn = (by: number) => {
    const p = photo();
    if (p) lib.turn(p, by);
  };
  const edit = () => {
    const p = photo();
    if (!p) return;
    setProblem("");
    opens.open(p.id, undefined, EDITOR).catch((e: Error) => setProblem(`This photo couldn’t be opened in Markup: ${e.message}`));
  };
  const print = () => {
    const p = photo();
    if (!p) return;
    setProblem("");
    printing.print(p.id).catch((e: Error & { code?: string }) => {
      // Its dialog is already showing: nothing's wrong.
      if (e.code !== "limit_exceeded") setProblem(`This photo couldn’t be printed: ${e.message}`);
    });
  };
  return dialog(
    {
      hidden: () => lib.viewing() < 0,
      w: () => size().width,
      h: () => size().height,
      padding: 0,
      gap: 0,
      class: "viewer",
      onCancel: () => lib.close(),
      onCopy: copy,
      actions: [{ id: "print", run: print }],
    },
    toolbar(
      { h: BAR, align: "center" },
      // First, so that it has the keyboard when the viewer opens.
      slider({
        value: () => Math.max(0, lib.viewing()),
        min: 0,
        max: () => Math.max(1, count() - 1),
        step: 1,
        w: 130,
        hidden: () => count() < 2,
        onChange: (v) => lib.open(Math.round(v)),
      }),
      label({ text: () => `${lib.viewing() + 1} of ${count()}`, size: 13, color: "$muted", w: 84 }),
      button({ icon: "chevron-left", class: "flat", onClick: () => lib.step(-1) }),
      button({ icon: "chevron-right", class: "flat", onClick: () => lib.step(1) }),
      label({ text: () => takenText(photo()?.taken), weight: "bold", align: "center", grow: 1, truncate: true }),
      // A big photo takes a moment: its thumbnail stands in meanwhile.
      vstack(
        { w: 150, gap: 3, hidden: () => shown() === "shown" },
        progressBar({ value: () => (shown() === "loading" ? { done: 0 } : null), text: false, thickness: 4 }),
        label({ text: () => (shown() === "failed" ? "Couldn’t show it" : "Loading full size…"), size: 11, color: "$muted" }),
      ),
      // A change here is undone here: the library's own Undo is behind the viewer.
      button({ icon: "undo-2", label: "Undo", hidden: () => lib.undoable() === null, onClick: () => lib.undo() }),
      toggle({
        label: "Favourite",
        checked: () => photo()?.favorite === true,
        onChange: (on) => {
          const p = photo();
          if (p) lib.setFavorite(p, on);
        },
      }),
      // Turned as it's drawn; its file stays as it is.
      button({ icon: "rotate-ccw", class: "flat", onClick: () => turn(-1) }),
      button({ icon: "rotate-cw", class: "flat", onClick: () => turn(1) }),
      toggle({ label: "Info", checked: info, onChange: setInfo }),
      // Into an album (a new one is named "New album", to rename from the grid),
      // or out of the one shown.
      menu({
        icon: "folder-plus",
        label: "Add to album",
        options: () => addOptions(lib.albums().filter((a) => a.id !== lib.album()?.id)),
        onChoose: (name) => {
          const p = photo();
          if (!p) return;
          const a = lib.albums().find((x) => x.name === name);
          if (name === NEW_ALBUM) void lib.createAlbum("New album", [p.id]);
          else if (a) lib.addTo(a, [p.id]);
        },
      }),
      button({
        icon: "minus",
        label: "Take out",
        hidden: () => lib.album() === undefined,
        onClick: () => {
          const a = lib.album();
          const p = photo();
          if (a && p) lib.removeFrom(a, [p.id]);
        },
      }),
      button({ icon: "pencil", label: "Edit", hidden: () => !photo(), onClick: edit }),
      button({ icon: "copy", label: "Copy", hidden: () => !photo() || clipItem(photo()!) === null, onClick: copy }),
      button({ icon: "printer", label: "Print", onClick: print }),
      button({
        icon: "trash-2",
        label: "Delete",
        onClick: () => {
          const p = photo();
          if (p) lib.remove([p]);
        },
      }),
      menu({
        icon: "ellipsis",
        options: () => [backgroundChoice(), eraseChoice(lib.synced())],
        onChoose: (what) => {
          const p = photo();
          if (!p) return;
          if (what === eraseChoice(lib.synced())) lib.askErase([p]);
          else
            setAsBackground(shownBlob(p)).then(
              () => setBackground(shownBlob(p)),
              (e: unknown) => console.error(`set as background: ${e instanceof Error ? e.message : String(e)}`),
            );
        },
      }),
      button({ icon: "x", label: "Close", onClick: () => lib.close() }),
    ),
    printing.status(setPrintRows),
    hstack({ hidden: () => problem() === "", h: PROBLEM, padding: 8, align: "center", class: "info" }, label({ text: problem, size: 12, class: "err", truncate: true, grow: 1 })),
    hstack(
      { grow: 1, gap: 0 },
      // A new image node for each photo, decoded no bigger than it's shown.
      each(
        () => {
          const p = photo();
          return p ? [p] : [];
        },
        (p) => p.blob,
        (p) => stage(p(), shownW, shownH, () => photo()?.turn ?? 0, setShown),
        { w: shownW, h: shownH, class: "stage" },
      ),
      vstack(
        { w: INFO, h: shownH, padding: 16, gap: 12, hidden: () => !info(), class: "info" },
        // The caption, bound to its document: one field per photo, made again as it changes.
        each(
          () => {
            const p = photo();
            return p ? [p] : [];
          },
          (p: Photo) => p.id,
          (p) => textField({ bind: { doc: p().id, path: "caption" }, placeholder: "Add a caption" }),
        ),
        fact("Taken", () => takenText(photo()?.taken)),
        fact("Camera", () => photo()?.camera ?? "Unknown"),
        fact("Size", () => (photo() ? sizeText(photo()!) : "")),
        fact("Position", () => positionText(photo()?.location)),
        fact("File", () => photo()?.file ?? "Unknown"),
      ),
    ),
  );
}
