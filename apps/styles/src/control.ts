// A row's control: what changes its value, by what the value is (controls.ts).
// A drag (of a number, a slider, or a colour in the picker) changes the sheet
// as it goes.

import { button, each, hstack, label, memo, select, signal, slider, textField, type UiNode } from "@idealos/sdk";
import {
  type Control, convert, FALLBACKS, four, printFont, printSizes, type Sizes, shownColor, typedSize, type Unit,
} from "./controls.ts";
import type { Pickers } from "./pickers.ts";
import type { Row } from "./rows.ts";

export interface ControlActions {
  /** Put a value in the sheet: false if it can't be. `dragging`: more are
   * coming, and they're one change to undo. */
  set(value: string, dragging?: boolean): Promise<boolean>;
  /** Take the sheet's own value out. */
  reset(): void;
  pickers: Pickers;
}

/** A field that keeps what's typed until it's in the sheet, then shows the
 * value in use again (another, if something beats what was typed). */
export function valueField(props: {
  value: () => string;
  submit: (text: string) => Promise<boolean>;
  reset: () => void;
  placeholder?: string;
  w?: number;
  grow?: number;
  /** For a number: the least it can be, and its steps. */
  scrub?: () => { min?: number; step: number };
  onScrub?: (text: string) => void;
}): UiNode {
  const [typed, setTyped] = signal<string | null>(null);
  return textField({
    value: () => typed() ?? props.value(),
    placeholder: props.placeholder,
    class: "code",
    w: props.w,
    grow: props.grow,
    scrub: props.scrub,
    onScrub: props.onScrub,
    onSubmit: (text) => {
      setTyped(text);
      const value = text.trim();
      if (value !== "") return void props.submit(value).then((done) => done && setTyped(null));
      props.reset();
      setTyped(null);
    },
  });
}

/** The value as text, whatever it is. */
export const rawField = (row: () => Row, on: ControlActions) =>
  valueField({ value: () => row().value, submit: on.set, reset: on.reset, placeholder: "Type a value, then Return", w: 80, grow: 1 });

const SIDES = ["T", "R", "B", "L"];
const CORNERS = ["TL", "TR", "BR", "BL"];

export function valueControl(row: () => Row, control: () => Control, on: ControlActions): UiNode {
  const as = <K extends Control["kind"]>(kind: K) => {
    // While one is taken down for another kind, the last of its own.
    let last = control() as Extract<Control, { kind: K }>;
    return () => {
      const c = control();
      if (c.kind === kind) last = c as Extract<Control, { kind: K }>;
      return last;
    };
  };
  const view: Record<Control["kind"], () => UiNode> = {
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
            on.pickers.font(row(), c().font.family, (family) => void on.set(printFont({ ...c().font, family }), true), on),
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
    text: () => hstack({}, rawField(row, on)),
  };
  // (Each is in a stack of its own, as a column would stretch it.)
  return hstack(
    { grow: 1, w: 80 },
    each(() => [control().kind], (k) => k, (k) => view[k()](), { grow: 1 }),
  );
}

function colorControl(row: () => Row, control: () => Extract<Control, { kind: "color" }>, on: ControlActions): UiNode {
  const variable = () => {
    const c = control().color;
    return c?.type === "var" ? c.name : null;
  };
  const shown = () => shownColor(row().resolved);
  const pick = () => on.pickers.color(row(), variable(), on);
  return hstack(
    { gap: 6, align: "center", grow: 1 },
    button({
      label: "",
      w: 22,
      h: 22,
      class: "swatch",
      color: () => {
        const c = shown();
        return c ? c.rgb + c.alpha : "transparent";
      },
      onClick: pick,
    }),
    each(
      () => [variable() === null ? "text" : "chip"],
      (k) => k,
      (k) =>
        k() === "text"
          ? hstack({}, rawField(row, on))
          : hstack({}, button({ label: () => variable() ?? "", class: "chip", onClick: pick })),
      { grow: 1 },
    ),
  );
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
    ...[null, 0, 1, 2, 3].map((i) =>
      hstack(
        { gap: 3, align: "center", hidden: () => "variable" in sizes() || split() !== (i !== null) },
        ...(i === null ? [] : [label({ text: () => names()[i]!, size: 10, color: "$muted" })]),
        field(i),
      ),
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
