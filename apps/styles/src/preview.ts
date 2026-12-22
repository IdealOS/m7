// The preview: a sample of each section's elements, the ones open in the panel
// or, with none open, all of them. Edits to the system sheet show in it as they
// apply; an app's (the one it came with, then the edits) is put on the preview
// alone (a node's `style`), so it shows here as it does in that app's windows. Clicking one opens its section
// in the panel. Above them, the part being styled in each of its states (strip.ts).

import {
  button, buttonGroup, checkbox, details, graph, hstack, image, label, menu, progress, scroll, select, signal, slider, split, table, textArea,
  textField, toggle, toolbar, vstack, type UiNode,
} from "@idealos/sdk";
import { titleBarHeight } from "./controls.ts";
import type { Editing } from "./editing.ts";
import type { Panel } from "./panel.ts";
import { type BarHeight, stateStrip } from "./strip.ts";

const BOOKS = [
  ["Middlemarch", "George Eliot"],
  ["Dune", "Frank Herbert"],
  ["Beloved", "Toni Morrison"],
  ["Emma", "Jane Austen"],
] as const;

/** The samples with nothing in them to work. */
const STILL = new Set(["theme", "window", "titlebar", "progress", "media", "classes"]);

/** Opens a section of the panel, at a part if its key is given. */
type Show = (id: string, key?: string) => void;

/** Each section's sample, by its id. What takes a press itself opens its section
 * as it's used; the rest open it when pressed anywhere. */
function samples(show: Show, system: () => boolean, barHeight: BarHeight): Record<string, () => UiNode[]> {
  const [on, setOn] = signal(true);
  const [level, setLevel] = signal(60);
  const [picked, setPicked] = signal<readonly number[]>([1]);
  const turn = (id: string) => (to: boolean) => {
    setOn(to);
    show(id);
  };
  const slide = (to: number) => {
    setLevel(to);
    show("slider");
  };
  const note = (text: string) => label({ text, color: "$muted", size: 12 });
  const titleBar = (candy: string) => {
    const h = () => barHeight(candy ? "candy-titlebar" : "titlebar");
    // As the compositor sizes them: two thirds of the bar, their icons about half that.
    const size = () => Math.round((h() * 2) / 3);
    const frameButton = (icon: "x" | "minus" | "menu", cls: string) =>
      button({ icon, class: `titlebar-button ${cls}`, w: size, h: size, size: () => Math.round((size() * 13) / 24) });
    return hstack(
      { class: `titlebar${candy}`, h, align: "center", gap: 2, padding: [0, 4] },
      frameButton("x", "close-button"),
      frameButton("minus", "min-button"),
      hstack({ grow: 1, justify: "center" }, hstack({ padding: [0, 6], class: candy && "candy-title-back" }, label({ text: "A window", class: "window-title" }))),
      frameButton("menu", "menu-button"),
    );
  };
  const sampleWindow = (candy = "") =>
    vstack(
      { class: "window sample-window", w: 220, gap: 0 },
      titleBar(candy),
      hstack({ h: 1, class: "titlebar-line" }),
      vstack({ padding: 12, gap: 8, align: "start" }, label({ text: "What's in it." }), button({ label: "OK", class: "primary" })),
    );
  const tile = (cls: string, text = "", textClass = "") =>
    vstack({ class: cls, w: 104, h: 56, align: "center", justify: "center" }, label({ text, class: textClass }));
  const effect = (caption: string, node: UiNode) => vstack({ gap: 4, align: "center" }, node, label({ text: caption, size: 11, color: "$muted" }));
  const rows = (props: { columns?: boolean }) =>
    table(
      {
        columns: props.columns ? [{ key: "t", title: "Title", width: 140, grow: 1 }, { key: "a", title: "Author", width: 140 }] : [],
        count: BOOKS.length,
        rowHeight: 26,
        striped: props.columns,
        selectable: "single",
        selected: picked,
        onSelectionChange: (rows) => {
          setPicked(rows);
          show(props.columns ? "table" : "list");
        },
        h: props.columns ? 130 : 104,
      },
      (i) => hstack({ align: "center" }, ...(BOOKS[i] ?? []).slice(0, props.columns ? 2 : 1).map((text) => label({ text, truncate: true }))),
    );
  return {
    theme: () => [
      label({ text: "Body text, and a muted line below it." }),
      label({ text: "Secondary text", color: "$muted" }),
      label({ text: "Something that went wrong", color: "$danger" }),
      details({ summary: "A closed section" }, label({ text: "What's in it." })),
      details({ summary: "An open section", open: true, padding: [0, 0, 0, 22] }, label({ text: "What's in it." })),
    ],
    button: () => [
      hstack({ gap: 8, wrap: true }, button({ label: "Plain", onClick: () => show("button", "button.") }), button({ label: "Icon", icon: "star", onClick: () => show("button", "button.") }),
        button({ label: "Main action", class: "primary", onClick: () => show("button", ".primary") })),
    ],
    segmented: () => [buttonGroup({}, ...["Day", "Week", "Month"].map((t) => ({ label: t, onClick: () => show("segmented") })))],
    text: () => [
      textField({ placeholder: "A text field", onSelect: () => show("text", "text_field.") }),
      textArea({ value: "A text area\nwith two lines", h: 60, onSelect: () => show("text", "text_area.") }),
    ],
    checkbox: () => [checkbox({ label: "Checkbox", checked: on, onChange: turn("checkbox") })],
    toggle: () => [toggle({ label: "Toggle", checked: on, onChange: turn("toggle") })],
    slider: () => [slider({ value: level, min: 0, max: 100, w: 200, onChange: slide })],
    select: () => [select({ options: ["One", "Two", "Three"], value: "One", onChange: () => show("select") })],
    menu: () => [
      menu({ label: "Actions", options: ["Cut", "Copy", "Paste"], onChoose: () => show("menu") }),
      vstack(
        // (An open menu is the system's to style, in an app too.)
        { class: "menu-surface sample-menu", w: 120, padding: [4, 0], hidden: () => !system(), onClick: () => show("menu") },
        ...["Cut", "Copy", "Paste"].map((t) => hstack({ padding: [4, 12] }, label({ text: t }))),
      ),
    ],
    window: () => [hstack({ padding: [4, 8, 24, 8] }, sampleWindow())],
    titlebar: () => [hstack({ gap: 20, wrap: true, padding: [4, 8, 24, 8] }, sampleWindow(), sampleWindow(" candy-titlebar"))],
    toolbar: () => [
      toolbar({ class: "border-bottom" }, button({ label: "Back", onClick: () => show("toolbar") }), button({ label: "Forward", onClick: () => show("toolbar") })),
      split({ h: 60 }, label({ text: "One side" }), label({ text: "The other" })),
      note("A dialog covers its window: the colour picker is one."),
    ],
    list: () => [rows({})],
    table: () => [rows({ columns: true })],
    progress: () => [progress({ value: () => level() / 100, w: 200 })],
    scrollbars: () => [scroll({ h: 80, gap: 4, class: "sample-menu", padding: 8 }, ...Array.from({ length: 12 }, (_, i) => label({ text: `Line ${i + 1}` })))],
    media: () => [
      hstack({ gap: 12 }, graph({ values: [0.2, 0.5, 0.4, 0.8, 0.6, 0.9, 0.7], w: 140, h: 56 }), image({ blob: "", w: 84, h: 56 })),
      note("The Terminal app shows a terminal."),
    ],
    classes: () => [
      note("Effects to write into a class, from this app's own sheet:"),
      hstack(
        { gap: 16, wrap: true, padding: [4, 4, 12, 4] },
        effect("box-shadow ×2", tile("fx-card")),
        effect("inset", tile("fx-inset")),
        effect("glow", tile("fx-glow")),
        effect("gradient", tile("fx-gradient")),
        effect("background-grain", tile("fx-grain")),
        effect("text-shadow", tile("fx-plain", "Shadow", "fx-text-shadow")),
        effect("glowing text", tile("fx-night", "Neon", "fx-neon")),
        effect("text-outline", tile("fx-plain", "Outline", "fx-outline")),
      ),
    ],
  };
}

export function previewPane(e: Editing, sections: readonly { id: string; title: string; system?: boolean }[], panel: Panel): UiNode {
  const system = () => e.target() === "system";
  const barHeight: BarHeight = (cls) => {
    const style = e.cascade().computed({ root: false, kind: null, class: cls, state: null }, e.theme(), ["titlebar"]);
    return titleBarHeight(style.get("height")?.value);
  };
  const all = samples(panel.show, system, barHeight);
  // The theme is everything's, so its sample is everything.
  const shown = (id: string, systems = false) => {
    if (systems && !system()) return false;
    const now = panel.open();
    return now.length === 0 || now.includes("theme") || now.includes(id);
  };
  return vstack(
    { grow: 1, gap: 0, style: () => (system() ? null : `${e.shipped()}\n${e.css()}`) },
    stateStrip(panel, barHeight),
    scroll(
      { padding: 16, gap: 16, grow: 1 },
      label({
        text: () =>
          e.shipped() === ""
            ? "No sheet was found with this app: these samples show your edits over the system's sheet."
            : "These samples show the sheet the app came with, with your edits over it.",
        color: "$muted",
        hidden: system,
      }),
      ...sections.flatMap(({ id, title, system: systems }) => {
        const sample = all[id];
        if (!sample) return [];
        return [
          vstack(
            { gap: 8, hidden: () => !shown(id, systems) },
            hstack({ onClick: () => panel.show(id) }, label({ text: title.toUpperCase(), size: 11, weight: "bold", color: "$muted" })),
            // A stack that hears clicks takes them from the widgets in it, so
            // only those with nothing to work do.
            vstack({ gap: 8, onClick: STILL.has(id) ? () => panel.show(id) : undefined }, ...sample()),
          ),
        ];
      }),
    ),
  );
}
