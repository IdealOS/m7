// What there is to style: a section for each kind of element, with the parts a
// style sheet can reach, the states each can be in and the properties it reads.
// The compositor is what decides these (draw.rs, layout.rs and scene.rs read
// each part's style); this writes them down for the panel. A test checks that
// every selector of the built-in sheet is here.

import { parseSelector, resets, type Rule, type Selector, type State, STATES } from "./rules.ts";

export interface Part {
  /** What it is, or "" where its selector says it best. */
  name: string;
  /** What's written in the sheet for it. */
  selector: Selector;
  /** What it is besides: its kind, if the selector is a class alone, and its
   * other classes. Rules for those reach it too. */
  kind?: string;
  classes?: readonly string[];
  /** The states it can be in, for rules of their own. */
  states: readonly State[];
  /** The properties it reads, in the order to list them. */
  reads: readonly string[];
  /** The system's sheet alone styles it. */
  system?: boolean;
}

export interface Section {
  id: string;
  title: string;
  /** The system's sheet alone styles these; an app's can't. */
  system?: boolean;
  /** It lists the variables too. */
  variables?: boolean;
  parts: readonly Part[];
}

// The properties, in groups as the compositor reads them.
const BACKGROUND = ["background", "background-grain"];
const BORDER = ["border-color", "border-width", "border-style", "border-radius", "border-image"];
const SIDES = ["border-top", "border-right", "border-bottom", "border-left"];
const BOX = [...BACKGROUND, ...BORDER, ...SIDES, "box-shadow"];
/** The ring round any widget, and how its changes of state fade. */
const WIDGET = ["outline", "outline-offset", "transition"];
const FONT = ["font-family", "font-size", "font-weight", "font-style"];
const TEXT = ["color", ...FONT];
const FIELD = ["caret-color", "selection-color", "placeholder-color"];
const SIZES = ["height", "padding", "gap"];
const EFFECTS = ["text-shadow", "text-outline", "background-clip"];
/** Everything, for a class that may be on any widget. */
export const ALL = [...BOX, ...TEXT, ...EFFECTS, "accent-color", ...FIELD, ...SIZES, ...WIDGET];

const PRESSED: readonly State[] = ["hover", "active", "focus", "disabled"];

type More = Pick<Part, "kind" | "classes" | "system">;
function part(name: string, selector: string, states: readonly State[], reads: readonly string[], more: More = {}): Part {
  const s = parseSelector(selector);
  if (!s) throw new Error(`no such selector: ${selector}`);
  return { name, selector: s, states, reads, ...more };
}

const BUTTON = [...BOX, ...TEXT, ...SIZES, ...WIDGET];
const THUMB = ["background", "border-color", "border-width"];
const button = (name: string, selector: string, classes?: readonly string[]) =>
  part(name, selector, PRESSED, BUTTON, { kind: "button", classes });

export const SECTIONS: readonly Section[] = [
  {
    id: "theme",
    title: "Theme colours and sizes",
    variables: true,
    parts: [part("Everything's text and accent", ":root", [], ["color", "accent-color", ...FONT])],
  },
  {
    id: "button",
    title: "Button",
    parts: [
      button("Button", "button"),
      button("Main action", ".primary"),
      button("Day in a date picker", ".calendar-day"),
      button("Today in a date picker", ".calendar-today", ["calendar-day"]),
    ],
  },
  {
    id: "segmented",
    title: "Segmented buttons",
    parts: [
      part("Group", ".segmented", [], BOX, { kind: "hstack" }),
      button("Every button", ".segment"),
      button("First button", ".segment-first", ["segment"]),
      button("Last button", ".segment-last", ["segment"]),
      button("Only button", ".segment-only", ["segment"]),
      part("Divider", ".segment-divider", [], ["background"], { kind: "rect" }),
    ],
  },
  {
    id: "text",
    title: "Text field and text area",
    parts: [
      part("Text field", "text_field", ["hover", "focus", "disabled"], [...BOX, ...TEXT, ...FIELD, "height", "padding", ...WIDGET]),
      part("Text area", "text_area", ["hover", "focus", "disabled"], [...BOX, ...TEXT, ...FIELD, "padding", ...WIDGET]),
    ],
  },
  {
    id: "checkbox",
    title: "Checkbox",
    parts: [
      part("Checkbox", "checkbox", ["hover", "active", "focus", "disabled", "checked"], [
        "background", "accent-color", "border-color", "border-width", "border-radius", ...TEXT, ...WIDGET,
      ]),
    ],
  },
  {
    id: "toggle",
    title: "Toggle",
    parts: [
      part("Track and label", "toggle", ["hover", "active", "focus", "disabled", "checked"], ["background", "accent-color", ...TEXT, ...WIDGET]),
      part("Thumb", ".toggle-thumb", ["hover", "active", "focus", "disabled", "checked"], [...THUMB, "border-radius", "height"], { kind: "rect" }),
    ],
  },
  {
    id: "slider",
    title: "Slider",
    parts: [
      part("Slider", "slider", PRESSED, ["background", "accent-color", ...WIDGET]),
      part("Thumb", ".slider-thumb", PRESSED, [...THUMB, "border-radius", "height"], { kind: "rect" }),
      part("Track", ".slider-track", [], ["height", "border-radius"], { kind: "rect" }),
    ],
  },
  { id: "select", title: "Select", parts: [part("Select", "select", PRESSED, BUTTON)] },
  {
    id: "menu",
    title: "Menu",
    parts: [
      part("Menu button", "menu", PRESSED, BUTTON),
      // (Its colour and border are the compositor's own choice.)
      part("Open menu", ".menu-surface", [], [...BACKGROUND, "box-shadow"], { kind: "rect", system: true }),
    ],
  },
  {
    id: "window",
    title: "Window",
    system: true,
    // (Its border's colour is the compositor's own choice: `--border`.)
    parts: [part("Window", ".window", ["focus"], [...BACKGROUND, "border-width", "border-radius", "box-shadow"], { kind: "rect" })],
  },
  {
    id: "titlebar",
    title: "Window title bar",
    system: true,
    parts: [
      part("Title bar", ".titlebar", ["hover", "active", "focus"], [...BACKGROUND, "border-radius", "height"], { kind: "rect" }),
      part("Title", ".window-title", ["focus"], [...TEXT, "text-shadow", "text-outline"], { kind: "text" }),
      part("Line under it", ".titlebar-line", [], ["background"], { kind: "rect" }),
      button("Every button", ".titlebar-button"),
      button("Close button", ".close-button", ["titlebar-button"]),
      button("Maximize button", ".max-button", ["titlebar-button"]),
      button("Minimize button", ".min-button", ["titlebar-button"]),
      button("Menu button", ".menu-button", ["titlebar-button"]),
      part("Candy-cane title bar", ".candy-titlebar", ["hover", "active", "focus"], [...BACKGROUND, "border-radius", "height"], {
        kind: "rect",
        classes: ["titlebar"],
      }),
      part("Behind a candy-cane title", ".candy-title-back", [], [...BACKGROUND, "border-radius"], { kind: "rect" }),
    ],
  },
  {
    id: "battery",
    title: "Battery in the top bar",
    system: true,
    parts: [
      button("Battery", ".battery"),
      button("When it's low", ".battery-low", ["battery"]),
      button("When it's nearly out", ".battery-critical", ["battery"]),
    ],
  },
  {
    id: "toolbar",
    title: "Toolbar, dialog and split",
    parts: [
      part("Toolbar", "toolbar", [], BOX),
      part("Dialog", "dialog", [], BOX),
      part("Split's divider", "split", ["hover"], ["border-color"]),
      part("Rule along the top", ".border-top", [], ["border-top"]),
      part("Rule along the right", ".border-right", [], ["border-right"]),
      part("Rule along the bottom", ".border-bottom", [], ["border-bottom"]),
      part("Rule along the left", ".border-left", [], ["border-left"]),
    ],
  },
  {
    id: "list",
    title: "List",
    parts: [
      part("Row", ".list-row", ["hover", "odd", "selected"], ["background", "color"], { kind: "rect" }),
      button("Arrow that opens a row or section", ".disclosure"),
      part("Card that's one control", ".pressable", PRESSED, BOX, { kind: "vstack" }),
    ],
  },
  {
    id: "table",
    title: "Table",
    parts: [
      part("Header", ".table-header", [], ["background", "border-color", ...TEXT, "height", "padding"], { kind: "rect" }),
      part("Grid lines", ".table-grid", [], ["border-color", "border-width", "border-right", "border-bottom"], { kind: "rect" }),
    ],
  },
  {
    id: "progress",
    title: "Progress bar",
    parts: [
      part("Track", "progress", [], [...BOX, "height"]),
      part("Part done", ".progress-fill", [], ["background", "border-radius"], { kind: "rect" }),
    ],
  },
  {
    id: "scrollbars",
    title: "Scroll bars",
    parts: [
      part("Scroll bar", ".scrollbar", [], ["height", "border-radius"], { kind: "rect" }),
      part("While hovered or dragged", ".scrollbar-wide", [], ["height", "border-radius"], { kind: "rect" }),
    ],
  },
  {
    id: "media",
    title: "Terminal, images and graphs",
    parts: [
      part("Terminal", "terminal", ["focus"], [...BACKGROUND, "border-color", "border-width", "border-radius", ...TEXT, "caret-color", "selection-color"]),
      part("Image", "image", [], ["background", "border-color", "border-width", "border-radius"]),
      part("Graph", "graph", [], [...BOX, "accent-color"]),
    ],
  },
];

/** The last section's id: the sheet's own classes, and any other selector in it. */
export const CLASSES = "classes";

/** A selector without its state, to compare parts by. */
export function partKey(s: Selector): string {
  return s.root ? ":root" : `${s.kind ?? ""}.${s.class ?? ""}`;
}

const KNOWN = new Set(SECTIONS.flatMap((s) => s.parts.map((p) => partKey(p.selector))));

/** A part for a selector the catalog doesn't have: it may be on anything. Its
 * states are those any widget has, and `used`. */
export function classPart(selector: Selector, used: readonly State[] = []): Part {
  const s = { ...selector, state: null };
  return { name: "", selector: s, states: STATES.filter((x) => PRESSED.includes(x) || used.includes(x)), reads: ALL };
}

/** What a rule with a state can't set, so that a state never changes a size. */
const SIZED = new Set([...FONT, ...SIZES]);

/** `part` in one of its states: what `part:state` sets, and may set. */
export function statePart(part: Part, state: State): Part {
  return { ...part, selector: { ...part.selector, state }, states: [], reads: part.reads.filter((p) => !SIZED.has(p)) };
}

/** The sections for a sheet with these rules (with those an app came with): the catalog's that its target can
 * style, and one for what else it has (and `added`, about to be). */
export function sections(rules: readonly Rule[], target: "system" | "app", added: readonly Selector[] = []): Section[] {
  const own = new Map<string, { selector: Selector; used: State[] }>();
  for (const s of [...rules.flatMap((r) => r.selectors.map((w) => w.selector)), ...added]) {
    if (!s || KNOWN.has(partKey(s))) continue;
    const found = own.get(partKey(s)) ?? { selector: s, used: [] };
    if (s.state) found.used.push(s.state);
    own.set(partKey(s), found);
  }
  return [
    ...(target === "system"
      ? SECTIONS
      : SECTIONS.filter((s) => !s.system).map((s) => ({ ...s, parts: s.parts.filter((p) => !p.system) }))),
    { id: CLASSES, title: target === "system" ? "Your classes" : "The app's classes", parts: [...own.values()].map((c) => classPart(c.selector, c.used)) },
  ];
}

/** Whether `part` reads property `name`: it's listed, or sets or is part of one that is. */
export function readsProperty(part: Part, name: string): boolean {
  return (
    part.reads.includes(name) ||
    part.reads.some((p) => resets({ name: p, value: "" }).includes(name)) ||
    resets({ name, value: "" }).some((p) => part.reads.includes(p))
  );
}
