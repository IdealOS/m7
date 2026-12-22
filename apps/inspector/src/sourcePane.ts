// The Source tab: the chosen window's app's source files on the left, and one of
// them on the right, styled as code. Choosing a node shows the file it was made
// in, scrolled to the call that made it with that line marked; choosing a file
// from the list shows it from the top. It's a view: the text can be selected and
// copied, not changed.

import {
  button,
  effect,
  hstack,
  label,
  split,
  textArea,
  textControl,
  untrack,
  virtualList,
  vstack,
  type UiNode,
} from "@idealos/sdk";
import { fileName, lineRange, sourceTitle, syntaxOf } from "./source.ts";
import type { SourceStore } from "./sourceStore.ts";

const ROW = 26;
/** Lines after the call kept in view below it. */
const CONTEXT = 12;

/** `none()` says why no window has source to show ("" when one may); `hint()` what to do while no file is shown. */
export function sourcePane(src: SourceStore, none: () => string, hint: () => string): UiNode {
  const code = textControl();
  const files = () => src.listing()?.files ?? [];
  // Each new answer is scrolled to its line, or to the top. After the text has gone
  // out: the selection counts characters in the text the area has. A line
  // further down is selected first, so the call ends up with some of what
  // follows it in view rather than at the bottom edge.
  effect(() => {
    const s = src.shown();
    if (!s) return;
    const [from] = lineRange(s.text, s.line ?? 1);
    const [below] = lineRange(s.text, (s.line ?? 1) + CONTEXT);
    setTimeout(() => {
      untrack(() => {
        if (s.line !== undefined) code.select(below);
        code.select(from);
      });
    }, 0);
  });
  const empty = () => none() || src.noFiles()?.text || "";
  const instead = () => {
    if (src.shown()) return "";
    return src.noFile()?.text ?? (src.loading() || !src.listing() ? "Reading…" : hint());
  };
  const colour = (plain: boolean | undefined) => (plain === false ? "$danger" : "$muted");
  return vstack(
    { grow: 1 },
    vstack(
      { padding: 16, hidden: () => empty() === "" },
      label({ text: empty, color: () => colour(none() ? true : src.noFiles()?.plain) }),
    ),
    split(
      { ratio: 0.25, grow: 1, hidden: () => empty() !== "" },
      virtualList(
        {
          count: () => files().length,
          rowHeight: ROW,
          selectable: "single",
          grow: 1,
          selected: () => {
            const i = files().indexOf(src.shown()?.path ?? "");
            return i < 0 ? [] : [i];
          },
          onSelectionChange: ([i]) => {
            const path = i === undefined ? undefined : files()[i];
            if (path !== undefined && path !== src.shown()?.path) src.open(path);
          },
        },
        (i) =>
          hstack(
            { align: "center", padding: [0, 10] },
            label({
              text: () => {
                const l = src.listing();
                const path = l?.files[i];
                return l && path !== undefined ? fileName(l, path) : "";
              },
              truncate: true,
              grow: 1,
            }),
          ),
      ),
      vstack(
        { grow: 1, padding: [6, 10], gap: 6 },
        hstack(
          { gap: 8, align: "center", hidden: () => instead() !== "" },
          label({
            text: () => {
              const s = src.shown();
              return s ? sourceTitle(s) : "";
            },
            weight: "bold",
            truncate: true,
            grow: 1,
          }),
          button({ icon: "refresh-cw", label: "Reload", onClick: src.reload }),
        ),
        label({ text: instead, color: () => colour(src.noFile()?.plain), hidden: () => instead() === "" }),
        textArea({
          value: () => src.shown()?.text ?? "",
          syntax: () => syntaxOf(src.shown()?.path ?? ""),
          readOnly: true,
          highlight: () => {
            const s = src.shown();
            return s?.line === undefined ? [] : [lineRange(s.text, s.line)];
          },
          class: "code",
          control: code,
          grow: 1,
          h: "fill",
          hidden: () => instead() !== "",
        }),
      ),
    ),
  );
}
