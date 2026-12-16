// The state strip: the part being styled, drawn once in each of its states side
// by side, as the screen has them in the theme it shows. Each is made to look as
// if it were in its state (`force_state`), so all can be seen at once.

import {
  button, checkbox, each, hstack, label, menu, select, slider, split, terminal, textArea, textField, toggle, vstack, type UiNode,
} from "@idealos/sdk";
import type { Part } from "./catalog.ts";
import { partKey } from "./catalog.ts";
import { type Panel, stateName } from "./panel.ts";
import { printSelector, type State } from "./rules.ts";

/** What a button of these classes shows, where it isn't a word. */
const ICONS: Record<string, "x" | "square" | "minus" | "menu" | "$disclosure-icon"> = {
  "close-button": "x",
  "max-button": "square",
  "min-button": "minus",
  "menu-button": "menu",
  "titlebar-button": "x",
  disclosure: "$disclosure-icon",
};

/** How tall a title bar of class `titlebar` or `candy-titlebar` is. */
export type BarHeight = (cls: "titlebar" | "candy-titlebar") => number;

/** `part` drawn in `state`, or as it is. */
function drawn(part: Part, state: State | null, barHeight: BarHeight): UiNode {
  const own = part.selector.class ?? "";
  // A check mark is a prop's to draw, and brings its state.
  const checked = state === "checked";
  const look = { class: [...(part.classes ?? []), own].join(" ").trim(), force_state: checked ? null : state };
  switch (own) {
    case "slider-thumb":
      return slider({ value: 60, w: 110, ...look, class: "" });
    case "toggle-thumb":
      return toggle({ label: "Toggle", checked, ...look, class: "" });
    case "window":
      return vstack({ ...look, class: "window sample-window", w: 110, h: 64, padding: 10 }, label({ text: "A window" }));
    case "titlebar":
    case "candy-titlebar":
      return hstack({ ...look, w: 110, h: () => barHeight(own), align: "center", justify: "center" }, label({ text: "A window", ...look, class: "window-title" }));
    case "window-title":
      return label({ text: "A window", ...look });
    case "list-row":
      return hstack({ ...look, w: 110, h: 26, align: "center", padding: [0, 8] }, label({ text: "Dune" }));
    case "calendar-day":
    case "calendar-today":
      return button({ label: "12", ...look });
  }
  switch (part.selector.kind ?? part.kind) {
    case "button": {
      const icon = ICONS[own];
      return icon ? button({ icon, w: 20, h: 20, size: 12, ...look }) : button({ label: "Button", ...look });
    }
    case "text_field":
      return textField({ value: "Text", w: 110, ...look });
    case "text_area":
      return textArea({ value: "Some\ntext", w: 110, h: 52, ...look });
    case "checkbox":
      return checkbox({ label: "Checkbox", checked, ...look });
    case "toggle":
      return toggle({ label: "Toggle", checked, ...look });
    case "slider":
      return slider({ value: 60, w: 110, ...look });
    case "select":
      return select({ options: ["One", "Two"], value: "One", w: 90, ...look });
    case "menu":
      return menu({ label: "Actions", options: ["Cut", "Copy"], ...look });
    case "split":
      return split({ w: 110, h: 44, ...look }, label({ text: "One" }), label({ text: "Other" }));
    case "terminal":
      return terminal({ pty: "", w: 110, h: 52, ...look });
    case "label":
    case "text":
      return label({ text: "Some text", ...look });
    default:
      // A class may be on anything: text in a box shows the most of it.
      return vstack({ padding: [6, 12], ...look }, label({ text: "Some text" }));
  }
}

const nameOf = (part: Part) => part.name || printSelector(part.selector);

export function stateStrip(panel: Panel, barHeight: BarHeight): UiNode {
  const styled = panel.styled;
  const choose = (name: string) => {
    const part = styled()?.parts.find((p) => nameOf(p) === name);
    if (part) panel.pick(part);
  };
  return vstack(
    { gap: 8, padding: [12, 16], class: "border-bottom", hidden: () => styled() === null },
    hstack(
      { gap: 8, align: "center" },
      label({ text: "STATES", size: 11, weight: "bold", color: "$muted" }),
      select({
        options: () => styled()?.parts.map(nameOf) ?? [],
        value: () => (styled() ? nameOf(styled()!.part) : ""),
        onChange: choose,
        hidden: () => (styled()?.parts.length ?? 0) < 2,
      }),
      label({ text: () => (styled() ? nameOf(styled()!.part) : ""), weight: "bold", size: 12, hidden: () => (styled()?.parts.length ?? 0) > 1 }),
    ),
    // Drawn again for another part, or other states.
    each(
      () => (styled() ? [styled()!.part] : []),
      (p) => `${partKey(p.selector)} ${p.states.join()}`,
      (p) =>
        hstack(
          { gap: 14, wrap: true, align: "end" },
          ...[null, ...p().states].map((state) =>
            vstack(
              { gap: 6, align: "center" },
              drawn(p(), state, barHeight),
              label({ text: state ? stateName(p(), state) : "Normal", size: 11, color: "$muted" }),
            ),
          ),
        ),
    ),
  );
}
