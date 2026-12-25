// A dialog to choose an icon for the chosen node's `icon` (or an icon node's
// `name`) from every icon the compositor has, narrowed by typing. Selecting one,
// by click or arrow key, puts it on the app's window straight away, so icons can
// be tried in place; Done (or Enter, or a double-click) keeps it, and Cancel (or
// Escape) puts back what was there.

import {
  button,
  countText,
  dialog,
  hstack,
  icon,
  label,
  memo,
  numberText,
  signal,
  textControl,
  textField,
  virtualList,
  vstack,
  type UiNode,
} from "@idealos/sdk";
import { ICON_NAMES } from "./icons.ts";
import { describe, formatValue, matchIcons } from "./model.ts";
import type { Store } from "./store.ts";

const ROW = 28;

export interface IconPicker {
  view: UiNode;
  /** Open it for prop `key` of the chosen node. */
  open: (key: string) => void;
}

export function iconPicker(s: Store): IconPicker {
  /** The prop being chosen for, while the dialog is open. */
  const [key, setKey] = signal<string | undefined>(undefined);
  const [query, setQuery] = signal("");
  /** The icon on the node now, as the picker last set it (or found it). */
  const [current, setCurrent] = signal<string | undefined>(undefined);
  /** What the prop was when the dialog opened, for Cancel to put back. */
  let before = { value: undefined as unknown, overridden: false, changed: false };
  const matches = memo(() => matchIcons(ICON_NAMES, query()));
  const name = (i: number) => matches()[i];
  const search = textControl();

  const close = () => {
    setKey(undefined);
    setQuery("");
  };
  const show = (n: string | null) => {
    const k = key();
    if (k === undefined || n === current()) return;
    setCurrent(n ?? undefined);
    before.changed = true;
    void s.setProp(k, n ?? "");
  };
  const done = (n?: string | null) => {
    if (n !== undefined) show(n);
    close();
  };
  const cancel = () => {
    const k = key();
    // An app's own value comes back by resetting; an earlier edit, by setting it again.
    if (k !== undefined && before.changed) void (before.overridden ? s.setProp(k, formatValue(before.value)) : s.reset(k));
    close();
  };

  const view = dialog(
    { hidden: () => key() === undefined, onCancel: cancel, gap: 10, padding: 16, w: 420 },
    label({
      text: () => {
        const n = s.node();
        return `Choose an icon${n ? ` for ${describe(n)}` : ""}`;
      },
      size: 16,
      weight: "bold",
      truncate: true,
    }),
    textField({
      search: true,
      placeholder: "Search icons",
      value: query,
      control: search,
      onChange: setQuery,
      onSubmit: () => matches().length > 0 && done(matches()[0]),
    }),
    label({
      text: () => {
        const n = matches().length;
        if (query().trim() === "") return countText(n, "icon", "icons");
        return n === 0 ? "No icon has that name." : `${numberText(n)} of ${countText(ICON_NAMES.length, "icon", "icons")}`;
      },
      size: 12,
      color: "$muted",
    }),
    virtualList(
      {
        count: () => matches().length,
        rowHeight: ROW,
        selectable: "single",
        h: 320,
        selected: () => {
          const i = matches().indexOf(current() ?? "");
          return i < 0 ? [] : [i];
        },
        onSelectionChange: (rows) => {
          const n = name(rows[0] ?? -1);
          if (n !== undefined) show(n);
        },
        onActivate: (i) => done(name(i)),
      },
      (i) =>
        hstack(
          { gap: 10, align: "center", padding: [0, 10] },
          icon({ name: () => name(i) ?? "", size: 18 }),
          label({ text: () => name(i) ?? "", truncate: true, grow: 1 }),
        ),
    ),
    hstack(
      { gap: 8 },
      button({ icon: "circle-off", label: "No icon", onClick: () => done(null) }),
      vstack({ grow: 1 }),
      button({ label: "Cancel", onClick: cancel }),
      button({ label: "Done", class: "primary", onClick: () => done() }),
    ),
  );

  return {
    view,
    open: (k) => {
      const n = s.node();
      const value = n?.props[k];
      before = { value, overridden: k in (n?.overridden ?? {}), changed: false };
      setCurrent(typeof value === "string" ? value : undefined);
      setQuery("");
      setKey(k);
      search.focus();
    },
  };
}
