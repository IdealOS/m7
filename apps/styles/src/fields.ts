// The small controls that rows and layers are made of: a field that keeps
// what's typed, a size, and a colour.

import { button, each, hstack, label, signal, textField, type UiNode } from "@idealos/sdk";
import { shownLength, typedLength, opacity, withOpacity } from "./layers.ts";
import type { Pickers } from "./pickers.ts";
import { type Color, type Length, parseColor, printColor } from "./values.ts";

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
  scrub?: () => { min?: number; max?: number; step: number };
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

/** `node` with its name before it. */
export const named = (name: string, ...node: UiNode[]) =>
  hstack({ gap: 4, align: "center" }, label({ text: name, size: 11, color: "$muted" }), ...node);

/** A plain number, such as an angle: dragged across, stepped or typed. */
export function numberField(props: {
  value: () => number;
  set: (n: number, dragging: boolean) => void;
  min?: number;
  max?: number;
  step?: number;
  w?: number;
}): UiNode {
  const put = (text: string, dragging: boolean) => {
    const n = /^[+-]?[\d.]+\s*(%|px|deg|°)?$/.test(text.trim()) ? parseFloat(text) : NaN;
    if (Number.isNaN(n)) return false;
    props.set(Math.min(props.max ?? Infinity, Math.max(props.min ?? -Infinity, n)), dragging);
    return true;
  };
  return valueField({
    value: () => String(Math.round(props.value() * 10) / 10),
    w: props.w ?? 50,
    scrub: () => ({ min: props.min, max: props.max, step: props.step ?? 1 }),
    onScrub: (text) => put(text, true),
    submit: async (text) => put(text, false),
    reset: () => props.set(Math.max(0, props.min ?? 0), false),
  });
}

/** One size of a layer: a number is px, and it may say rem, or be a variable. */
export function lengthField(props: {
  value: () => Length | null;
  set: (l: Length, dragging: boolean) => void;
  negative?: boolean;
  /** The least it can be. */
  min?: number;
}): UiNode {
  const put = (text: string, dragging: boolean) => {
    const l = typedLength(text, props.negative);
    if (!l || (l.type === "number" && l.n < (props.min ?? -Infinity))) return false;
    props.set(l, dragging);
    return true;
  };
  const rem = () => {
    const l = props.value();
    return l?.type === "number" && l.unit === "rem";
  };
  return valueField({
    value: () => shownLength(props.value()),
    w: 50,
    scrub: () => ({ min: props.min ?? (props.negative ? undefined : 0), step: rem() ? 0.1 : 1 }),
    onScrub: (text) => put(text, true),
    submit: async (text) => put(text, false),
    reset: () => put(String(props.min ?? 0), false),
  });
}

/** A colour: a swatch and a variable's name that open the picker, or its text.
 * `opacity` adds how much it shows, for one that's written out. */
export function colorField(props: {
  /** What it's of, as the picker leaves it out of those to choose. */
  name: () => string;
  color: () => Color | null;
  set: (c: Color, dragging: boolean) => void;
  /** Put back what there was before the picker opened. */
  cancel: () => () => void;
  /** Text that isn't a colour was typed: whether it could be used anyway. */
  other?: (text: string) => Promise<boolean>;
  reset?: () => void;
  pickers: Pickers;
  placeholder?: string;
  opacity?: boolean;
}): UiNode {
  const { pickers, color } = props;
  const variable = () => {
    const c = color();
    return c?.type === "var" ? c.name : null;
  };
  const put = (text: string, dragging: boolean) => {
    const c = parseColor(text);
    if (c) props.set(c, dragging);
    return c !== null;
  };
  const pick = () => pickers.color(props.name(), color(), (v) => void put(v, true), props.cancel());
  return hstack(
    { gap: 6, align: "center", grow: 1 },
    button({
      label: "",
      w: 22,
      h: 22,
      class: "swatch",
      color: () => {
        const c = pickers.shown(color());
        return c ? c.rgb + c.alpha : "transparent";
      },
      onClick: pick,
    }),
    each(
      () => [variable() === null ? "text" : "chip"],
      (k) => k,
      (k) =>
        k() === "text"
          ? hstack(
              {},
              valueField({
                value: () => {
                  const c = color();
                  return c ? printColor(c) : "";
                },
                submit: async (text) => put(text, false) || (await props.other?.(text)) === true,
                reset: () => props.reset?.(),
                placeholder: props.placeholder,
                w: 80,
                grow: 1,
              }),
            )
          : hstack({}, button({ label: () => variable() ?? "", class: "chip", onClick: pick })),
      { grow: 1 },
    ),
    ...(props.opacity
      ? [
          hstack(
            { hidden: () => opacity(color()) === null },
            named(
              "Opacity %",
              numberField({
                value: () => opacity(color()) ?? 100,
                set: (n, dragging) => {
                  const c = color();
                  if (c) props.set(withOpacity(c, n), dragging);
                },
                min: 0,
                max: 100,
                w: 44,
              }),
            ),
          ),
        ]
      : []),
  );
}
