// A row's control: what changes its value, by what the value is (controls.ts).
// A drag (of a number, a slider, or a colour in the picker) changes the sheet
// as it goes.

import { button, countText, each, hstack, label, memo, rect, select, signal, slider, toggle, vstack, type UiNode } from "@idealos/sdk";
import {
  type Control, convert, FALLBACKS, four, printFont, printSizes, type Sizes, typedSize, type Unit,
} from "./controls.ts";
import { colorField, lengthField, named, numberField, valueField } from "./fields.ts";
import { gradientEditor, strip } from "./gradient.ts";
import { nameOf } from "./gradients.ts";
import { layerList } from "./layerlist.ts";
import {
  type Background, BOX_PRESETS, GRADIENT_PRESETS, MOST, MOST_GRADIENTS, OUTLINE_PRESETS, replaced, TEXT_PRESETS, writeBackground,
  writeOutlines, writeShadows,
} from "./layers.ts";
import type { Pickers } from "./pickers.ts";
import type { Row } from "./rows.ts";
import {
  type Color, FADES, type Gradient, type Outline, printColor, printOutlines, printShadows, printTransitions, type Shadow, type Transition,
} from "./values.ts";

export interface ControlActions {
  /** Put a value in the sheet: false if it can't be. `dragging`: more are
   * coming, and they're one change to undo. */
  set(value: string, dragging?: boolean): Promise<boolean>;
  /** Take the sheet's own value out. */
  reset(): void;
  pickers: Pickers;
}

const PLACEHOLDER = "Type a value, then Return";

/** The value as text, whatever it is. */
export const rawField = (row: () => Row, on: ControlActions) =>
  valueField({ value: () => row().value, submit: on.set, reset: on.reset, placeholder: PLACEHOLDER, w: 80, grow: 1 });

const SIDES = ["T", "R", "B", "L"];
const CORNERS = ["TL", "TR", "BR", "BL"];

/** A row's control: what goes beside its name, and for a list, what goes under it. */
type Parts = [inline: UiNode, below?: UiNode];

/** The control for `row`, in the row that `frame` makes round it. */
export function valueControl(row: () => Row, control: () => Control, on: ControlActions, frame: (...parts: Parts) => UiNode): UiNode {
  const as = <K extends Control["kind"]>(kind: K) => {
    // While one is taken down for another kind, the last of its own.
    let last = control() as Extract<Control, { kind: K }>;
    return () => {
      const c = control();
      if (c.kind === kind) last = c as Extract<Control, { kind: K }>;
      return last;
    };
  };
  const view: Record<Control["kind"], () => UiNode | Parts> = {
    color: () => colorControl(row, as("color"), on),
    sizes: () => sizesControl(row, as("sizes"), on),
    choice: () => {
      const c = as("choice");
      return hstack({}, select({ options: () => [...c().options], value: () => c().value, onChange: (v) => void on.set(v) }));
    },
    font: () => {
      const c = as("font");
      return hstack(
        { gap: 6, align: "center", grow: 1 },
        button({
          label: () => c().font.family ?? "No font named",
          w: 80,
          grow: 1,
          onClick: () =>
            on.pickers.font(c().font.family, (family) => void on.set(printFont({ ...c().font, family }), true), restore(row(), on)),
        }),
        select({
          options: () => [...new Set([...FALLBACKS, c().font.fallback])],
          value: () => c().font.fallback,
          onChange: (fallback) => void on.set(printFont({ ...c().font, fallback })),
        }),
      );
    },
    grain: () => {
      const c = as("grain");
      return hstack(
        { gap: 8, align: "center", grow: 1 },
        slider({ min: 0, max: 1, step: 0.01, value: () => c().amount, grow: 1, onChange: (v) => void on.set(String(v), true) }),
        label({ text: () => c().amount.toFixed(2), class: "code prop", w: 34 }),
      );
    },
    icon: () => {
      const c = as("icon");
      return hstack(
        {},
        button({
          icon: () => c().name,
          label: () => c().name || "Choose an icon",
          onClick: () => on.pickers.icon(row().name, c().name, (name) => void on.set(name, true), restore(row(), on)),
        }),
      );
    },
    background: () => backgroundControl(row, as("background"), on),
    shadows: () => shadowsControl(row, as("shadows"), on),
    outlines: () => outlinesControl(row, as("outlines"), on),
    transitions: () => transitionsControl(as("transitions"), on),
    text: () => hstack({}, rawField(row, on)),
  };
  return each(
    () => [control().kind],
    (k) => k,
    (k) => {
      const made = view[k()]();
      return Array.isArray(made) ? frame(...made) : frame(made);
    },
  );
}

/** What puts `row` back as the sheet has it now. */
function restore(row: Row, on: ControlActions): () => void {
  const was = row.own?.decl.value;
  return () => (was === undefined ? on.reset() : void on.set(was));
}

function colorControl(row: () => Row, control: () => Extract<Control, { kind: "color" }>, on: ControlActions): UiNode {
  return colorField({
    name: () => row().name,
    color: () => control().color,
    set: (c, dragging) => void on.set(printColor(c), dragging),
    cancel: () => restore(row(), on),
    other: (text) => on.set(text),
    reset: on.reset,
    pickers: on.pickers,
    placeholder: PLACEHOLDER,
  });
}

/** The colour under everything, "+" for a gradient over it, and those there are. */
function backgroundControl(row: () => Row, control: () => Extract<Control, { kind: "background" }>, on: ControlActions): Parts {
  const now = () => control().background;
  const set = (b: Background, dragging = false) => on.set(writeBackground(b), dragging);
  const layered = () => now().gradients.length > 0;
  const { add, list } = layerList<Gradient>({
    items: () => now().gradients,
    set: (gradients, dragging) => set({ ...now(), gradients }, dragging),
    most: MOST_GRADIENTS,
    presets: GRADIENT_PRESETS,
    swatch: (g) => strip(g, 40, 16, on.pickers, true),
    text: nameOf,
    editor: (g, write) => gradientEditor(g, write, on.pickers),
  });
  const color = () =>
    colorField({
      name: () => row().name,
      color: () => now().color,
      set: (color, dragging) => void set({ ...now(), color }, dragging),
      cancel: () => restore(row(), on),
      other: (text) => on.set(text),
      reset: () => (layered() ? void set({ ...now(), color: null }) : on.reset()),
      pickers: on.pickers,
      placeholder: layered() ? "No colour" : PLACEHOLDER,
    });
  // Alone, the colour is beside the name; with gradients, it's under them.
  return [
    hstack(
      { gap: 4, align: "center", grow: 1 },
      each(() => [layered()], String, (is) => (is() ? hstack({}, layerCount(() => now().gradients.length)) : hstack({}, color())), { grow: 1 }),
      add,
    ),
    vstack(
      { gap: 4, grow: 1, hidden: () => !layered() },
      list,
      each(
        () => (layered() ? ["color"] : []),
        (k) => k,
        () =>
          hstack(
            { gap: 6, align: "center", padding: [0, 2, 0, 6] },
            label({ text: "Under them", size: 11, color: "$muted" }),
            color(),
            button({ icon: "trash-2", class: "flat", size: 13, w: 24, h: 22, hidden: () => now().color === null, onClick: () => void set({ ...now(), color: null }) }),
          ),
      ),
    ),
  ];
}

function shadowsControl(row: () => Row, control: () => Extract<Control, { kind: "shadows" }>, on: ControlActions): Parts {
  const box = control().of === "box";
  const { add, list } = layerList<Shadow>({
    items: () => control().shadows,
    set: (items, dragging) => on.set(writeShadows(items), dragging),
    most: MOST,
    presets: box ? BOX_PRESETS : TEXT_PRESETS,
    swatch: (s) => colorSwatch(() => s().color, on),
    text: (s) => printShadows([s]),
    editor: (s, write) => {
      const size = (name: string, key: "x" | "y" | "blur" | "spread", negative: boolean) =>
        named(name, lengthField({ value: () => s()[key], set: (l, dragging) => void write({ ...s(), [key]: l }, dragging), negative }));
      return vstack(
        { gap: 8 },
        hstack({ gap: 8, align: "center", wrap: true }, size("X", "x", true), size("Y", "y", true), size("Blur", "blur", false), size("Spread", "spread", true)),
        layerColor(() => s().color, (color, dragging) => void write({ ...s(), color }, dragging), row, on),
        ...(box ? [toggle({ label: "Inset", checked: () => s().inset, onChange: (inset) => void write({ ...s(), inset }) })] : []),
      );
    },
  });
  return listed(add, list, () => control().shadows.length, "No shadow");
}

function outlinesControl(row: () => Row, control: () => Extract<Control, { kind: "outlines" }>, on: ControlActions): Parts {
  const { add, list } = layerList<Outline>({
    items: () => control().outlines,
    set: (items, dragging) => on.set(writeOutlines(items), dragging),
    most: MOST,
    presets: OUTLINE_PRESETS,
    // The first is innermost, so another goes round them.
    add: "last",
    swatch: (o) => colorSwatch(() => o().color, on),
    text: (o) => printOutlines([o]),
    editor: (o, write) =>
      vstack(
        { gap: 8 },
        hstack({}, named("Width", lengthField({ value: () => o().width, set: (width, dragging) => void write({ ...o(), width }, dragging), min: 1 }))),
        layerColor(() => o().color, (color, dragging) => void write({ ...o(), color }, dragging), row, on),
      ),
  });
  return listed(add, list, () => control().outlines.length, "No outline");
}

/** A layer's colour, which the picker puts back with the whole value. */
const layerColor = (color: () => Color | null, set: (c: Color, dragging: boolean) => void, row: () => Row, on: ControlActions) =>
  colorField({
    name: () => row().name, color, set, cancel: () => restore(row(), on), pickers: on.pickers, placeholder: "The text's colour", opacity: true,
  });

const colorSwatch = (color: () => Color | null, on: ControlActions) =>
  rect({
    w: 16,
    h: 16,
    radius: 3,
    color: () => {
      const c = on.pickers.shown(color());
      return c ? c.rgb + c.alpha : "transparent";
    },
    border_color: "$control-border",
    border_width: 1,
  });

const layerCount = (count: () => number, none = "") =>
  label({
    text: () => (count() === 0 ? none : `${countText(count(), "layer", "layers")}${count() > 1 ? ", the first on top" : ""}`),
    size: 12,
    color: "$muted",
    grow: 1,
    w: 40,
    truncate: true,
  });

/** A list, with how many there are and its "+" beside the name. */
const listed = (add: UiNode, list: UiNode, count: () => number, none: string): Parts => [
  hstack({ gap: 4, align: "center", grow: 1 }, layerCount(count, none), add),
  vstack({ grow: 1, hidden: () => count() === 0 }, list),
];

/** The easings, as the menu names them. */
const EASINGS: Readonly<Record<string, string>> = {
  Ease: "ease", "Ease in": "ease-in", "Ease out": "ease-out", "Ease in and out": "ease-in-out", Linear: "linear",
};

/** What fades, for how long and how: a line for each. */
function transitionsControl(control: () => Extract<Control, { kind: "transitions" }>, on: ControlActions): Parts {
  const now = () => control().transitions;
  const set = (ts: Transition[], dragging = false) => void on.set(ts.length === 0 ? "none" : printTransitions(ts), dragging);
  const line = (i: () => number) => {
    let last = now()[i()]!;
    const t = () => (last = now()[i()] ?? last);
    const change = (to: Partial<Transition>, dragging = false) => set(replaced(now(), i(), { ...t(), ...to }), dragging);
    const easing = () => Object.keys(EASINGS).find((k) => EASINGS[k] === (t().ease ?? "ease"))!;
    return hstack(
      { gap: 6, align: "center", wrap: true },
      select({ options: () => [...new Set([...FADES, t().property ?? "all"])], value: () => t().property ?? "all", w: 130, onChange: (property) => change({ property }) }),
      slider({ min: 0, max: () => Math.max(1000, t().ms ?? 0), step: 10, w: 110, value: () => t().ms ?? 0, onChange: (ms) => change({ ms }, true) }),
      numberField({ value: () => t().ms ?? 0, set: (ms, dragging) => change({ ms }, dragging), min: 0, max: 5000, step: 10 }),
      label({ text: "ms", size: 11, color: "$muted" }),
      select({ options: Object.keys(EASINGS), value: easing, onChange: (k) => change({ ease: EASINGS[k] ?? "ease" }) }),
      button({ icon: "trash-2", class: "flat", size: 13, w: 24, h: 22, onClick: () => set(now().filter((_, j) => j !== i())) }),
    );
  };
  const add = button({
    icon: "plus",
    class: "flat",
    w: 26,
    h: 24,
    onClick: () => {
      // "None" stands alone, so one takes its place.
      const had = now().filter((t) => t.property !== "none");
      const property = had.length === 0 ? "all" : FADES.find((f) => !had.some((t) => t.property === f)) ?? "all";
      set([...had, { property, ms: 200, ease: "ease-out" }]);
    },
  });
  return [
    hstack(
      { gap: 4, align: "center", grow: 1 },
      label({ text: () => (now().length === 0 ? "Nothing fades" : "What fades, and how long it takes"), size: 12, color: "$muted", grow: 1, w: 40, truncate: true }),
      add,
    ),
    each(() => now().map((_, i) => i), String, line, { gap: 4, grow: 1, hidden: () => now().length === 0 }),
  ];
}

function sizesControl(row: () => Row, control: () => Extract<Control, { kind: "sizes" }>, on: ControlActions): UiNode {
  const [apart, setApart] = signal(false);
  const sizes = () => control().sizes;
  const numbers = () => {
    const s = sizes();
    return "variable" in s ? [] : s.numbers;
  };
  const unit = (): Unit => {
    const s = sizes();
    return "variable" in s ? "px" : s.unit;
  };
  // Sides that differ are shown each alone.
  const split = memo(() => control().most === 4 && !("variable" in sizes()) && (apart() || numbers().length > 1));
  const set = (s: Sizes, dragging = false) => on.set(printSizes(s), dragging);
  /** The numbers with side `i` (or all of them, for null) changed. */
  const put = (i: number | null, n: number) => (i === null ? [n] : four(numbers()).map((was, j) => (j === i ? n : was)));
  const field = (i: number | null) =>
    valueField({
      value: () => (numbers().length === 0 ? "" : String(i === null ? numbers()[0] : four(numbers())[i])),
      w: i === null ? 60 : 44,
      scrub: () => ({ min: control().negative ? undefined : 0, step: unit() === "rem" ? 0.1 : 1 }),
      onScrub: (text) => {
        const t = typedSize(text, unit());
        if (t) void set({ numbers: put(i, t.n), unit: unit() }, true);
      },
      submit: (text) => {
        const t = typedSize(text, unit());
        // Typed whole (`var(--radius)`, `4px 8px`), it's the value.
        if (!t) return on.set(text);
        if (i === null) return set({ numbers: [t.n], unit: t.unit });
        return set({ numbers: put(i, convert(t.n, t.unit, unit())), unit: unit() });
      },
      reset: on.reset,
    });
  const names = () => (row().name.includes("radius") ? CORNERS : SIDES);
  const chosen = () => {
    const s = sizes();
    return "variable" in s ? s.variable : s.unit;
  };
  const chooseUnit = (to: string) => {
    if (to.startsWith("--")) return void set({ variable: to });
    // From a variable, the size it comes to.
    const was = "variable" in sizes() ? typedSize(row().resolved, "px") : null;
    const from = was?.unit ?? unit();
    const now = was ? [was.n] : numbers();
    if (now.length > 0) void set({ numbers: now.map((n) => convert(n, from, to as Unit)), unit: to as Unit });
  };
  return hstack(
    { gap: 6, align: "center", grow: 1, wrap: true },
    hstack({ hidden: () => "variable" in sizes() || split() }, field(null)),
    // (Made when they differ: few do, and there are hundreds of rows.)
    each(
      () => (split() ? ["sides"] : []),
      (k) => k,
      () =>
        hstack(
          { gap: 6, wrap: true },
          ...[0, 1, 2, 3].map((i) =>
            hstack({ gap: 3, align: "center" }, label({ text: () => names()[i]!, size: 10, color: "$muted" }), field(i)),
          ),
        ),
      { hidden: () => !split() },
    ),
    button({
      icon: () => (split() ? "unlink-2" : "link-2"),
      class: "flat",
      w: 24,
      h: 24,
      hidden: () => control().most === 1 || "variable" in sizes(),
      onClick: () => {
        const together = split();
        setApart(!together);
        // Linked again, they're all the first.
        if (together && numbers().length > 1) void set({ numbers: numbers().slice(0, 1), unit: unit() });
      },
    }),
    select({
      options: () => [...new Set(["px", "rem", ...on.pickers.sizes(row().name), chosen()])],
      value: chosen,
      // (As wide as a variable's name only for one.)
      w: () => ("variable" in sizes() ? 170 : 64),
      onChange: chooseUnit,
    }),
  );
}
