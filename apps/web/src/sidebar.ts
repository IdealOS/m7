// The sidebar beside the page: the bookmarks, or the history, and the dialogs
// that rename a bookmark and clear the history. Clicking a bookmark or a visit
// opens it; a secondary click offers what else can be done with it.

import { button, buttonGroup, dialog, each, effect, hstack, label, scroll, signal, textField, vstack, type TextControl, type UiNode } from "@idealos/sdk";
import { renamedTo, type Bookmark } from "./bookmarks.ts";
import { type HistoryRow, type Visit } from "./history.ts";
import { type Asked, askText } from "./passwords.ts";

const RENAME = "Rename…";
const DELETE = "Delete";
const BOOKMARK_IT = "Add Bookmark";
const FORGET = "Delete from History";

export type Tab = "bookmarks" | "history";

export interface SidebarProps {
  shown: () => boolean;
  tab: () => Tab;
  onTab: (tab: Tab) => void;
  bookmarks: BookmarksProps;
  history: HistoryProps;
}

export interface BookmarksProps {
  list: () => Bookmark[];
  /** The bookmark for the page shown, if it has one. */
  current: () => Bookmark | undefined;
  onOpen: (b: Bookmark) => void;
  onRename: (b: Bookmark) => void;
  onDelete: (b: Bookmark) => void;
}

export interface HistoryProps {
  rows: () => HistoryRow[];
  /** Whether there's any history at all (before searching). */
  any: () => boolean;
  query: () => string;
  /** The search field, to focus from code. */
  search: TextControl;
  onQuery: (q: string) => void;
  onOpen: (v: Visit) => void;
  onBookmark: (v: Visit) => void;
  onDelete: (v: Visit) => void;
  onClear: () => void;
}

export const SIDEBAR_WIDTH = 240;
const INNER = SIDEBAR_WIDTH - 16;

export function sidebar(p: SidebarProps): UiNode {
  return vstack(
    { w: SIDEBAR_WIDTH, padding: [10, 8], gap: 8, class: "sidebar", hidden: () => !p.shown() },
    buttonGroup(
      {},
      { label: "Bookmarks", class: () => (p.tab() === "bookmarks" ? "on" : ""), onClick: () => p.onTab("bookmarks") },
      { label: "History", class: () => (p.tab() === "history" ? "on" : ""), onClick: () => p.onTab("history") },
    ),
    bookmarkList(p.bookmarks, () => p.tab() !== "bookmarks"),
    historyList(p.history, () => p.tab() !== "history"),
  );
}

function bookmarkList(p: BookmarksProps, hidden: () => boolean): UiNode {
  return scroll(
    { grow: 1, hidden },
    each(
      p.list,
      (b) => b.id,
      (b) =>
        button({
          label: () => b().title,
          class: () => (p.current()?.id === b().id ? "flat current" : "flat"),
          w: "fill",
          max_w: INNER,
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
      max_w: INNER,
      hidden: () => p.list().length > 0,
    }),
  );
}

function historyList(p: HistoryProps, hidden: () => boolean): UiNode {
  return vstack(
    { grow: 1, gap: 6, hidden },
    textField({ search: true, control: p.search, value: p.query, placeholder: "Search history", onChange: p.onQuery, w: "fill" }),
    scroll(
      { grow: 1 },
      each(
        p.rows,
        (r) => r.key,
        (r) => {
          const row = r();
          if (row.kind === "day") {
            return hstack({ padding: [8, 6, 2, 6] }, label({ text: row.label, size: 12, color: "$muted", weight: "bold" }));
          }
          const visit = () => {
            const now = r();
            return now.kind === "visit" ? now.visit : row.visit;
          };
          return button({
            label: () => visit().title,
            class: "flat",
            w: "fill",
            max_w: INNER,
            onClick: () => p.onOpen(visit()),
            contextMenu: [BOOKMARK_IT, FORGET],
            onContextMenu: (item) =>
              item === BOOKMARK_IT ? p.onBookmark(visit()) : item === FORGET ? p.onDelete(visit()) : undefined,
          });
        },
        { gap: 2 },
      ),
      label({
        text: () => (p.any() ? "Nothing in the history matches." : "Pages you open show here."),
        color: "$muted",
        size: 12,
        max_w: INNER,
        hidden: () => p.rows().length > 0,
      }),
    ),
    button({ label: "Clear History…", hidden: () => !p.any(), onClick: p.onClear }),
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

export interface FillProps {
  /** The login to agree to, or null to hide the question. */
  asked: () => Asked | null;
  onFill: (asked: Asked) => void;
  onCancel: () => void;
}

/** Asks before filling in a login saved for another address of the page's site. */
export function fillDialog(p: FillProps): UiNode {
  return dialog(
    { hidden: () => p.asked() === null, onCancel: p.onCancel, gap: 12, padding: 18, w: 400 },
    label({ text: "Fill in this password here?", size: 16, weight: "bold" }),
    label({ text: () => (p.asked() ? askText(p.asked()!) : ""), max_w: 364 }),
    hstack(
      { gap: 8, justify: "end" },
      button({ label: "Cancel", onClick: p.onCancel }),
      button({ label: "Fill In", class: "primary", onClick: () => p.asked() && p.onFill(p.asked()!) }),
    ),
  );
}

export interface ClearProps {
  shown: () => boolean;
  /** Clearing is under way. */
  busy: () => boolean;
  onClear: () => void;
  onCancel: () => void;
}

export function clearDialog(p: ClearProps): UiNode {
  return dialog(
    { hidden: () => !p.shown(), onCancel: p.onCancel, gap: 12, padding: 18, w: 380 },
    label({ text: "Clear history?", size: 16, weight: "bold" }),
    label({ text: "Every page opened in Web and Web Lite is forgotten. Bookmarks stay.", max_w: 344 }),
    hstack(
      { gap: 8, justify: "end" },
      button({ label: "Cancel", onClick: p.onCancel }),
      button({ label: () => (p.busy() ? "Clearing…" : "Clear History"), class: "primary", onClick: () => !p.busy() && p.onClear() }),
    ),
  );
}
