// A list of layers, the first on top: drag one to another place, hide it, take
// it out, or choose it to change it in the editor under the list. "+" adds one.

import { button, each, hstack, icon, label, menu, signal, virtualList, vstack, type UiNode } from "@idealos/sdk";
import { type Item, moved, replaced, roomFor } from "./layers.ts";

export interface LayerListProps<T> {
  items: () => readonly Item<T>[];
  /** Write the list. `dragging`: more changes are coming. */
  set: (items: Item<T>[], dragging?: boolean) => Promise<boolean>;
  /** The most that can show. */
  most: number;
  /** What to add, by name. */
  presets: Readonly<Record<string, T>>;
  /** Where a new one goes: on top, or the last of them. */
  add?: "first" | "last";
  swatch: (value: () => T) => UiNode;
  text: (value: T) => string;
  editor: (value: () => T, set: (value: T, dragging?: boolean) => Promise<boolean>) => UiNode;
}

const ROW = 30;

/** The "+" and the list, to put where they go. */
export function layerList<T>(props: LayerListProps<T>): { add: UiNode; list: UiNode } {
  const { items, set } = props;
  // The one being changed.
  const [chosen, setChosen] = signal<number | null>(null);
  const current = () => {
    const i = chosen();
    return i !== null && i < items().length ? i : null;
  };
  const room = () => roomFor(items(), props.most);
  const names = Object.keys(props.presets);
  const add = (name: string) => {
    const value = props.presets[name];
    if (value === undefined) return;
    const at = props.add === "last" ? items().length : 0;
    const next = [...items()];
    next.splice(at, 0, { hidden: !room(), value });
    void set(next);
    setChosen(at);
  };
  const move = (from: number, to: number) => {
    if (to < 0 || to >= items().length) return;
    void set(moved(items(), from, to));
    setChosen(to);
  };
  const row = (i: number) => {
    let last = items()[i]!;
    const item = () => (last = items()[i] ?? last);
    return hstack(
      { gap: 6, align: "center", padding: [0, 2, 0, 6] },
      icon({ name: "grip-vertical", size: 12, color: "$muted" }),
      props.swatch(() => item().value),
      label({ text: () => props.text(item().value), class: () => (item().hidden ? "code prop off" : "code prop"), w: 40, grow: 1, truncate: true }),
      button({
        icon: () => (item().hidden ? "eye-off" : "eye"),
        class: () => (item().hidden && !room() ? "flat full" : "flat"),
        size: 13,
        w: 24,
        h: 22,
        onClick: () => {
          // There are as many showing as can be.
          if (item().hidden && !room()) return;
          void set(replaced(items(), i, { ...item(), hidden: !item().hidden }));
        },
      }),
      button({
        icon: "trash-2",
        class: "flat",
        size: 13,
        w: 24,
        h: 22,
        onClick: () => {
          const was = chosen();
          void set(items().filter((_, j) => j !== i));
          if (was !== null) setChosen(was === i ? null : was > i ? was - 1 : was);
        },
      }),
    );
  };
  const editor = () => {
    let last = items()[current()!]!.value;
    const value = () => {
      const i = current();
      return (last = (i === null ? undefined : items()[i]?.value) ?? last);
    };
    return vstack(
      { gap: 6, padding: [6, 8, 8, 8], class: "layer-editor" },
      hstack(
        { gap: 2, align: "center" },
        label({ text: () => props.text(value()), class: "code prop", color: "$muted", w: 40, grow: 1, truncate: true }),
        // (A drag needs a pointer.)
        button({ icon: "arrow-up", class: "flat", size: 13, w: 24, h: 22, hidden: () => items().length < 2, onClick: () => move(current()!, current()! - 1) }),
        button({ icon: "arrow-down", class: "flat", size: 13, w: 24, h: 22, hidden: () => items().length < 2, onClick: () => move(current()!, current()! + 1) }),
        button({ icon: "x", class: "flat", size: 13, w: 24, h: 22, onClick: () => setChosen(null) }),
      ),
      props.editor(value, (v, dragging) => {
        const i = current();
        return i === null ? Promise.resolve(false) : set(replaced(items(), i, { ...items()[i]!, value: v }), dragging);
      }),
    );
  };
  return {
    add:
      names.length === 1
        ? button({ icon: "plus", class: "flat", w: 26, h: 24, onClick: () => add(names[0]!) })
        : menu({ label: "", icon: "plus", class: "flat", options: names, onChoose: add }),
    list: vstack(
      { gap: 4, hidden: () => items().length === 0 },
      virtualList(
        {
          count: () => items().length,
          rowHeight: ROW,
          h: () => items().length * ROW,
          selectable: "single",
          selected: () => (current() === null ? [] : [current()!]),
          onSelectionChange: ([i]) => setChosen(i ?? null),
          onReorder: move,
          class: "layers",
        },
        row,
      ),
      each(() => (current() === null ? [] : ["editor"]), (k) => k, editor),
    ),
  };
}
