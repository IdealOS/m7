// The Source tab: the TypeScript file the chosen node was made in, styled as
// code, scrolled to the call that made it with that line selected. It's read
// from the repository through devd, so only on a Mac's desktop. Typing in it
// changes nothing on disk: it's a view, read again with Reload.

import { button, effect, hstack, label, textArea, textControl, untrack, vstack, type UiNode } from "@idealos/sdk";
import { lineRange, sourceTitle } from "./source.ts";
import type { SourceStore } from "./sourceStore.ts";

/** Lines after the call kept in view below it. */
const CONTEXT = 12;

/** `reason()` says why there's no source to show, or "" when there may be. */
export function sourcePane(src: SourceStore, reason: () => string): UiNode {
  const code = textControl();
  const text = () => src.source()?.text ?? "";
  // Each new answer is scrolled to its line. After the text has gone out: the
  // selection counts characters in the text the area has. A line further down
  // is selected first, so the call ends up with some of what follows it in view
  // rather than at the bottom edge.
  effect(() => {
    const s = src.source();
    if (!s) return;
    const [from, to] = lineRange(s.text, s.line);
    const [below] = lineRange(s.text, s.line + CONTEXT);
    setTimeout(() => {
      untrack(() => {
        code.select(below);
        code.select(from, to);
      });
    }, 0);
  });
  const empty = () => reason() || src.error() || (src.loading() && !src.source() ? "Reading…" : "");
  return vstack(
    { grow: 1, padding: [6, 10], gap: 6 },
    hstack(
      { gap: 8, align: "center", hidden: () => empty() !== "" },
      label({
        text: () => {
          const s = src.source();
          return s ? sourceTitle(s) : "";
        },
        weight: "bold",
        truncate: true,
        grow: 1,
      }),
      button({ icon: "refresh-cw", label: "Reload", onClick: src.reload }),
    ),
    label({ text: empty, color: () => (src.error() && !reason() ? "$danger" : "$muted"), hidden: () => empty() === "" }),
    textArea({
      value: text,
      syntax: "typescript",
      class: "code",
      control: code,
      grow: 1,
      h: "fill",
      hidden: () => empty() !== "",
    }),
  );
}
