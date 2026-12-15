// The preview: a sample of each section's elements, the ones open in the panel
// or, with none open, all of them. Edits to the system sheet show in it as they
// apply; an app's show in that app's own windows.

import {
  button, buttonGroup, checkbox, graph, hstack, image, label, menu, progress, scroll, select, signal, slider, split, table, textArea,
  textField, toggle, toolbar, vstack, type UiNode,
} from "@idealos/sdk";
import type { Editing } from "./editing.ts";

const BOOKS = [
  ["Middlemarch", "George Eliot"],
  ["Dune", "Frank Herbert"],
  ["Beloved", "Toni Morrison"],
  ["Emma", "Jane Austen"],
] as const;

/** Each section's sample, by its id. */
function samples(): Record<string, () => UiNode[]> {
  const [on, setOn] = signal(true);
  const [level, setLevel] = signal(60);
  const [picked, setPicked] = signal<readonly number[]>([1]);
  const note = (text: string) => label({ text, color: "$muted", size: 12 });
  const titleBar = (candy: string) =>
    hstack(
      { class: `titlebar${candy}`, h: 28, align: "center", gap: 2, padding: [0, 4] },
      button({ icon: "x", class: "titlebar-button close-button", w: 20, h: 20 }),
      button({ icon: "minus", class: "titlebar-button min-button", w: 20, h: 20 }),
      hstack({ grow: 1, justify: "center" }, hstack({ padding: [0, 6], class: candy && "candy-title-back" }, label({ text: "A window", class: "window-title" }))),
      button({ icon: "menu", class: "titlebar-button menu-button", w: 20, h: 20 }),
    );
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
        onSelectionChange: setPicked,
        h: props.columns ? 130 : 104,
      },
      (i) => hstack({ align: "center" }, ...(BOOKS[i] ?? []).slice(0, props.columns ? 2 : 1).map((text) => label({ text, truncate: true }))),
    );
  return {
    theme: () => [
      label({ text: "Body text, and a muted line below it." }),
      label({ text: "Secondary text", color: "$muted" }),
      label({ text: "Something that went wrong", color: "$danger" }),
    ],
    button: () => [
      hstack({ gap: 8, wrap: true }, button({ label: "Plain" }), button({ label: "Icon", icon: "star" }), button({ label: "Main action", class: "primary" })),
    ],
    segmented: () => [buttonGroup({}, { label: "Day" }, { label: "Week" }, { label: "Month" })],
    text: () => [textField({ placeholder: "A text field" }), textArea({ value: "A text area\nwith two lines", h: 60 })],
    checkbox: () => [checkbox({ label: "Checkbox", checked: on, onChange: setOn })],
    toggle: () => [toggle({ label: "Toggle", checked: on, onChange: setOn })],
    slider: () => [slider({ value: level, min: 0, max: 100, w: 200, onChange: setLevel })],
    select: () => [select({ options: ["One", "Two", "Three"], value: "One" })],
    menu: () => [
      menu({ label: "Actions", options: ["Cut", "Copy", "Paste"] }),
      vstack(
        { class: "menu-surface sample-menu", w: 120, padding: [4, 0] },
        ...["Cut", "Copy", "Paste"].map((t) => hstack({ padding: [4, 12] }, label({ text: t }))),
      ),
    ],
    window: () => [hstack({ padding: [4, 8, 24, 8] }, sampleWindow())],
    titlebar: () => [hstack({ gap: 20, wrap: true, padding: [4, 8, 24, 8] }, sampleWindow(), sampleWindow(" candy-titlebar"))],
    toolbar: () => [
      toolbar({ class: "border-bottom" }, button({ label: "Back" }), button({ label: "Forward" })),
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

export function previewPane(e: Editing, sections: readonly { id: string; title: string }[], open: () => string[]): UiNode {
  const all = samples();
  // The theme is everything's, so its sample is everything.
  const shown = (id: string) => {
    const now = open();
    return now.length === 0 || now.includes("theme") || now.includes(id);
  };
  return scroll(
    { padding: 16, gap: 16, grow: 1 },
    label({
      text: "This sheet is an app's: its changes show in the app's own windows, not here.",
      color: "$muted",
      hidden: () => e.target() === "system",
    }),
    ...sections.flatMap(({ id, title }) => {
      const sample = all[id];
      return sample ? [vstack({ gap: 8, hidden: () => !shown(id) }, label({ text: title.toUpperCase(), size: 11, weight: "bold", color: "$muted" }), ...sample())] : [];
    }),
  );
}
