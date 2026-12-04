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
  hstack,
  image,
  label,
  signal,
  slider,
  textField,
  toggle,
  toolbar,
  vstack,
  type UiNode,
} from "@idealos/sdk";
import { setAsBackground, type Library } from "./library.ts";
import { positionText, sizeText, takenText, type Photo } from "./photos.ts";

/** The toolbar's height, which the photo leaves room for. */
const BAR = 48;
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

export function viewer(lib: Library, size: () => { width: number; height: number }): UiNode {
  const [info, setInfo] = signal(false);
  // Which photo was last made the background, to say so on its button.
  const [background, setBackground] = signal<string | null>(null);
  const photo = () => lib.current();
  const count = () => lib.photos().length;
  const shownW = () => Math.max(1, size().width - (info() ? INFO : 0));
  const shownH = () => Math.max(1, size().height - BAR);
  return dialog(
    {
      hidden: () => lib.viewing() < 0,
      w: () => size().width,
      h: () => size().height,
      padding: 0,
      gap: 0,
      class: "viewer",
      onCancel: () => lib.close(),
    },
    toolbar(
      { h: BAR, align: "center" },
      // First, so that it has the keyboard when the viewer opens.
      slider({
        value: () => Math.max(0, lib.viewing()),
        min: 0,
        max: () => Math.max(1, count() - 1),
        step: 1,
        w: 200,
        hidden: () => count() < 2,
        onChange: (v) => lib.open(Math.round(v)),
      }),
      label({ text: () => `${lib.viewing() + 1} of ${count()}`, size: 13, color: "$muted", w: 84 }),
      button({ icon: "chevron-left", class: "flat", onClick: () => lib.step(-1) }),
      button({ icon: "chevron-right", class: "flat", onClick: () => lib.step(1) }),
      label({ text: () => takenText(photo()?.taken), weight: "bold", align: "center", grow: 1, truncate: true }),
      // A delete here is undone here: the library's own Undo is behind the viewer.
      button({ icon: "undo-2", label: "Undo", hidden: () => lib.undoable() === null, onClick: () => lib.undo() }),
      toggle({
        label: "Favourite",
        checked: () => photo()?.favorite === true,
        onChange: (on) => {
          const p = photo();
          if (p) lib.setFavorite(p, on);
        },
      }),
      toggle({ label: "Info", checked: info, onChange: setInfo }),
      button({
        icon: "image",
        label: () => (photo() !== undefined && photo()?.blob === background() ? "Background set" : "Set as background"),
        onClick: () => {
          const p = photo();
          if (!p) return;
          setAsBackground(p.blob).then(
            () => setBackground(p.blob),
            (e: unknown) => console.error(`set as background: ${e instanceof Error ? e.message : String(e)}`),
          );
        },
      }),
      button({
        icon: "trash-2",
        label: "Delete",
        onClick: () => {
          const p = photo();
          if (p) lib.remove(p);
        },
      }),
      button({ icon: "x", label: "Close", onClick: () => lib.close() }),
    ),
    hstack(
      { grow: 1, gap: 0 },
      // A new image node for each photo, decoded no bigger than it's shown.
      each(
        () => {
          const p = photo();
          return p ? [p.blob] : [];
        },
        (hash) => hash,
        (hash) => image({ blob: hash(), w: shownW, h: shownH, fit: "contain" }),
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
