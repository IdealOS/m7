// The bookmarks beside the page, and the dialog that renames one. Clicking a
// bookmark opens it; a secondary click offers Rename and Delete.

import { button, dialog, each, effect, hstack, label, scroll, signal, textField, vstack, type UiNode } from "@idealos/sdk";
import { renamedTo, type Bookmark } from "./bookmarks.ts";

const RENAME = "Rename…";
const DELETE = "Delete";

export interface SidebarProps {
  shown: () => boolean;
  bookmarks: () => Bookmark[];
  /** The bookmark for the page shown, if it has one. */
  current: () => Bookmark | undefined;
  /** The last change that failed, for the user. */
  problem: () => string;
  onOpen: (b: Bookmark) => void;
  onRename: (b: Bookmark) => void;
  onDelete: (b: Bookmark) => void;
}

export const SIDEBAR_WIDTH = 220;

export function sidebar(p: SidebarProps): UiNode {
  return vstack(
    { w: SIDEBAR_WIDTH, padding: [10, 8], gap: 6, class: "sidebar", hidden: () => !p.shown() },
    label({ text: "Bookmarks", size: 12, color: "$muted", weight: "bold" }),
    scroll(
      { grow: 1 },
      each(
        p.bookmarks,
        (b) => b.id,
        (b) =>
          button({
            label: () => b().title,
            class: () => (p.current()?.id === b().id ? "flat current" : "flat"),
            w: "fill",
            max_w: SIDEBAR_WIDTH - 16,
            onClick: () => p.onOpen(b()),
            contextMenu: [RENAME, DELETE],
            onContextMenu: (item) => (item === RENAME ? p.onRename(b()) : item === DELETE ? p.onDelete(b()) : undefined),
          }),
        { gap: 2 },
      ),
      label({
        text: "No bookmarks yet. The star in the toolbar keeps the page you're on.",
        color: "$muted",
        size: 12,
        max_w: SIDEBAR_WIDTH - 16,
        hidden: () => p.bookmarks().length > 0,
      }),
    ),
    label({ text: p.problem, class: "err", size: 12, max_w: SIDEBAR_WIDTH - 16, hidden: () => p.problem() === "" }),
  );
}

export interface RenameProps {
  /** The bookmark being renamed, or null when the dialog is closed. */
  target: () => Bookmark | null;
  onSave: (b: Bookmark, title: string) => void;
  onCancel: () => void;
}

export function renameDialog(p: RenameProps): UiNode {
  // What's typed, starting from the name it has each time the dialog opens.
  const [typed, setTyped] = signal("");
  effect(() => setTyped(p.target()?.title ?? ""));
  const save = (text: string) => {
    const b = p.target();
    const title = renamedTo(text);
    if (b && title) p.onSave(b, title);
  };
  return dialog(
    { hidden: () => p.target() === null, onCancel: p.onCancel, gap: 12, padding: 18, w: 380 },
    label({ text: "Rename bookmark", size: 16, weight: "bold" }),
    label({ text: () => p.target()?.url ?? "", color: "$muted", size: 12, truncate: true }),
    textField({ value: typed, onChange: setTyped, onSubmit: save }),
    hstack(
      { gap: 8, justify: "end" },
      button({ label: "Cancel", onClick: p.onCancel }),
      button({ label: "Rename", class: "primary", onClick: () => save(typed()) }),
    ),
  );
}
