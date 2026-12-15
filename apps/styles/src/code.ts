// The code pane: the sheet's text, bound to its document, so each keystroke
// goes straight to the database and the compositor restyles at once; each
// mistake, marked and listed; and the built-in sheet to read. It's there while
// it's closed too, only hidden, as its text area keeps the undo history of the
// panel's changes.

import { button, each, hstack, label, scroll, signal, textArea, vstack, type UiNode } from "@idealos/sdk";
import type { Editing } from "./editing.ts";

export function codePane(e: Editing, builtin: string): UiNode {
  const [showBuiltin, setShowBuiltin] = signal(false);
  // Show mistake `i` in the text: select what's marked.
  const showMistake = (i: number) => {
    const m = e.marks()[i];
    if (m) e.show(m[0], m[1]);
  };
  return vstack(
    { gap: 8, padding: 12, w: 340, min_w: 340, class: "border-left", hidden: () => !e.codeOpen() },
    hstack(
      { gap: 8, align: "center" },
      label({ text: "Code", weight: "bold", grow: 1 }),
      button({ label: () => (showBuiltin() ? "Hide built-in" : "Show built-in"), onClick: () => setShowBuiltin(!showBuiltin()) }),
      button({ icon: "x", class: "flat", onClick: () => e.setCodeOpen(false) }),
    ),
    // The text area follows its document, so changes made elsewhere (the
    // panel, osctl style set, make style-watch, Reset) show in it as they
    // happen.
    each(
      () => {
        const id = e.doc();
        return id === undefined ? [] : [id];
      },
      (id) => id,
      (id) => textArea({ bind: { doc: id(), path: "css" }, class: "code", syntax: "css", h: "fill", marks: e.marks, highlight: e.flashing, control: e.editor }),
      { grow: 1 },
    ),
    // Each mistake, to click to its place in the text.
    scroll(
      { max_h: 110, hidden: () => e.mistakes().length === 0 },
      each(
        () => e.mistakes().map((m, i) => ({ ...m, i })),
        (m) => `${m.i}:${m.line}:${m.col}:${m.message}`,
        (m) =>
          button({
            label: () => `Line ${m().line}, column ${m().col}: ${m().message}`,
            icon: "circle-alert",
            class: "mistake",
            size: 12,
            onClick: () => showMistake(m().i),
          }),
        { gap: 2 },
      ),
    ),
    scroll({ h: 200, hidden: () => !showBuiltin() }, label({ text: builtin, class: "code" })),
  );
}
