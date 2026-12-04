// The chosen node's props, each in an editor that suits it: a checkbox for true
// or false, a number with buttons to step it, a menu of the values a prop can
// take (align, justify, weight), or a field. Typing changes the node on screen a
// moment later (the app isn't touched); the others change it at once. An icon
// prop shows the icon it names, with a button to choose one from all of them,
// and a changed prop has a button to put back the app's own value, shown under it.

import { button, checkbox, each, hstack, icon, label, scroll, select, textField, vstack, type UiNode } from "@idealos/sdk";
import { choiceOf, describe, editable, editorFor, formatValue, NO_CHOICE, stepped } from "./model.ts";
import type { Store } from "./store.ts";

/** How long after the last keystroke an edit is sent. */
const SEND_AFTER = 300;
const NAME_WIDTH = 96;

/** `browseIcons(key)` opens the icon picker for prop `key` of the chosen node. */
export function propsPane(s: Store, browseIcons: (key: string) => void): UiNode {
  const node = s.node;
  return scroll(
    { grow: 1, padding: 16, gap: 10 },
    label({
      text: () => {
        const n = node();
        return n ? describe(n) : "Choose a node in the tree, or Pick one on screen.";
      },
      size: 16,
      weight: "bold",
    }),
    label({
      text: () => {
        const n = node();
        if (!n) return "";
        const r = n.rect;
        return r ? `${Math.round(r.x)},${Math.round(r.y)}  ${Math.round(r.w)}×${Math.round(r.h)}` : "Not drawn";
      },
      size: 12,
      color: "$muted",
      hidden: () => node() === undefined,
    }),
    label({ text: s.error, color: "$danger", hidden: () => s.error() === "" }),
    label({
      text: "The compositor drew this node itself; only an app's nodes can be changed.",
      color: "$muted",
      hidden: () => !node()?.system,
    }),
    // One row per prop, made afresh for each node so every field starts from its value.
    each(
      () => {
        const n = node();
        return n ? editable(n).map((k) => `${n.id}:${k}`) : [];
      },
      (k) => k,
      (k) => propRow(s, k().slice(k().indexOf(":") + 1), browseIcons),
      { gap: 8 },
    ),
  );
}

/** Prop `key` of the chosen node: its name, its field, and a reset if it's changed. */
function propRow(s: Store, key: string, browseIcons: (key: string) => void): UiNode {
  const isIcon = key === "icon" || key === "name";
  const value = () => s.node()?.props[key];
  const overridden = () => s.node()?.overridden ?? {};
  const changed = () => key in overridden();
  let timer: number | undefined;
  const send = (text: string) => {
    if (timer !== undefined) clearTimeout(timer);
    timer = undefined;
    void s.setProp(key, text);
  };
  // Each row is made for one node (see propsPane), so its kind doesn't change.
  const editor = editorFor(s.node()?.type ?? "vstack", key);
  const field = textField({
    value: () => formatValue(value()),
    placeholder: "none",
    grow: 1,
    onChange: (text) => {
      if (timer !== undefined) clearTimeout(timer);
      timer = setTimeout(() => send(text), SEND_AFTER);
    },
    onSubmit: send,
  });
  const edit: UiNode[] =
    editor.kind === "check"
      ? [checkbox({ checked: () => value() === true, onChange: (on) => send(String(on)) }), hstack({ grow: 1 })]
      : editor.kind === "number"
        ? [
            field,
            button({ icon: "minus", onClick: () => send(String(stepped(value(), -editor.step))) }),
            button({ icon: "plus", onClick: () => send(String(stepped(value(), editor.step))) }),
          ]
        : editor.kind === "choice"
          ? [
              select({
                options: [...editor.options],
                value: () => choiceOf(value(), editor.options),
                onChange: (v) => send(v === NO_CHOICE ? "" : v),
              }),
              hstack({ grow: 1 }),
            ]
          : [field];
  return vstack(
    { gap: 2 },
    hstack(
      { gap: 8, align: "center" },
      label({ text: key, w: NAME_WIDTH, color: () => (changed() ? "$accent" : "$muted"), truncate: true }),
      icon({
        name: () => (typeof value() === "string" ? (value() as string) : ""),
        size: 16,
        hidden: () => !isIcon || typeof value() !== "string" || value() === "",
      }),
      ...edit,
      button({ icon: "search", hidden: !isIcon, onClick: () => browseIcons(key) }),
      button({
        icon: "rotate-ccw",
        hidden: () => !changed(),
        onClick: () => void s.reset(key),
      }),
    ),
    vstack(
      { padding: [0, 0, 0, NAME_WIDTH + 8], hidden: () => !changed() },
      label({
        text: () => {
          const own = overridden()[key];
          return `app's value: ${own === null || own === undefined ? "none" : JSON.stringify(own)}`;
        },
        size: 12,
        color: "$muted",
      }),
    ),
  );
}
