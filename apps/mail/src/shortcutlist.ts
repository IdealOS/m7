// The list of Gmail's keyboard shortcuts, which "?" shows.

import { button, dialog, hstack, label, vstack, type UiNode } from "moxonkit";
import { keysText, SHORTCUTS, type Shortcut } from "./shortcuts.ts";

const HALF = Math.ceil(SHORTCUTS.length / 2);

const column = (shortcuts: readonly Shortcut[]): UiNode =>
  vstack(
    { gap: 8, w: 290 },
    ...shortcuts.map((s) => hstack({ gap: 12, align: "center" }, label({ text: keysText(s), weight: "bold", w: 70 }), label({ text: s.text }))),
  );

export function shortcutList(props: { shown: () => boolean; close: () => void }): UiNode {
  return dialog(
    { hidden: () => !props.shown(), onCancel: props.close, gap: 14, padding: 18, w: 644 },
    label({ text: "Keyboard shortcuts", size: 18, weight: "bold" }),
    hstack({ gap: 28, align: "start" }, column(SHORTCUTS.slice(0, HALF)), column(SHORTCUTS.slice(HALF))),
    label({ text: "Turn them off in Settings, under Mail.", size: 12, color: "$muted" }),
    hstack({ justify: "end" }, button({ label: "Done", class: "primary", onClick: props.close })),
  );
}
