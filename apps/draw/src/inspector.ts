// The panel on the right: how what's selected looks, or, with nothing selected, how
// the next shape will, and the paper.

import {
  button, buttonGroup, hstack, label, scroll, select, slider, textArea, vstack, type ColorPicker, type TextControl, type UiNode,
} from "@idealos/sdk";
import type { Where } from "./history.ts";
import { type Align, type Arrow, type Dash, open, type Shape, type Side } from "./shapes.ts";
import type { Look } from "./tools.ts";

/** Colours a click away: greys, then a pale and a strong one of each hue. */
const PALE = ["none", "#ffffff", "#e9ecef", "#ffc9c9", "#ffec99", "#b2f2bb", "#a5d8ff", "#d0bfff"];
const STRONG = ["none", "#1e1e1e", "#868e96", "#e03131", "#f08c00", "#2f9e44", "#1971c2", "#7048e8"];
const PAPERS = ["#ffffff", "#f8f9fa", "#fff9db", "#e7f5ff", "#212529"];
const WIDTHS = ["1", "2", "3", "5", "8", "12", "20"];
const SIZES = ["12", "16", "20", "24", "32", "48", "64", "96"];
const DASHES: readonly [string, Dash][] = [["Solid", "solid"], ["Dashed", "dashed"], ["Dotted", "dotted"]];
const ARROWS: readonly [string, Arrow][] = [["No arrow", "none"], ["Arrow at the end", "end"], ["Arrows at both ends", "both"]];

export interface InspectorOptions {
  selected: () => readonly Shape[];
  look: () => Look;
  /** Give the selection, and the next shape, this look. `run` joins changes made in one go. */
  onLook: (look: Partial<Shape>, run?: string) => void;
  paper: () => string;
  onPaper: (color: string) => void;
  picker: ColorPicker;
  words: TextControl;
  /** Escape, in the words. */
  onWordsDone: () => void;
  restack: (where: Where) => void;
  group: () => void;
  ungroup: () => void;
  align: (side: Side) => void;
  duplicate: () => void;
  remove: () => void;
}

/** Every shape in `shapes`, those in groups too. */
function leaves(shapes: readonly Shape[]): Shape[] {
  return shapes.flatMap((s) => (s.kind === "group" ? leaves(s.parts ?? []) : [s]));
}

export function inspector(o: InspectorOptions): UiNode {
  const all = () => leaves(o.selected());
  const none = () => o.selected().length === 0;
  const one = () => (o.selected().length === 1 ? o.selected()[0] : undefined);
  const shaped = (s: Shape) => s.kind === "rect" || s.kind === "ellipse" || s.kind === "path";
  const wordy = (s: Shape) => s.kind === "text" || (shaped(s) && !!s.text);
  /** What the shapes that have one agree is their `key`, else the first's. */
  const value = <K extends keyof Shape>(key: K, of: (s: Shape) => boolean): Shape[K] | undefined => all().find((s) => of(s) && s[key] !== undefined)?.[key];

  const row = (props: { hidden?: () => boolean }, title: string, ...children: UiNode[]) =>
    vstack({ gap: 5, ...props }, label({ text: title, class: "heading" }), ...children);

  const colours = (list: readonly string[], now: () => string, set: (c: string, run?: string) => void) =>
    hstack(
      { gap: 3, align: "center" },
      ...list.map((c) =>
        button({
          w: 19, h: 19, label: c === "none" ? "×" : "", size: 12,
          ...(c === "none" ? {} : { color: c }),
          class: () => (now() === c ? "swatch picked" : "swatch"),
          onClick: () => set(c),
        }),
      ),
      button({ icon: "palette", class: "flat", onClick: () => o.picker.open(/^#/.test(now()) ? now().slice(0, 7) : "#ffffff", (c) => set(c, "colour")) }),
    );

  const fills = () => none() || all().some((s) => shaped(s) && !(s.kind === "path" && open(s.d ?? "")));
  const lines = () => none() || all().some(shaped);
  const width = () => String(none() ? o.look().strokeWidth : (value("strokeWidth", shaped) ?? 1));
  const size = () => String(none() ? o.look().textSize : (value("textSize", wordy) ?? o.look().textSize));
  const withNow = (list: string[], now: string) => (list.includes(now) ? list : [...list, now].sort((a, b) => Number(a) - Number(b)));
  const nameOf = <T,>(list: readonly (readonly [string, T])[], v: T) => list.find(([, x]) => x === v)?.[0] ?? list[0]![0];
  const chosen = <T,>(list: readonly (readonly [string, T])[], name: string): T => (list.find(([n]) => n === name) ?? list[0]!)[1];
  const act = (icon: string, onClick: () => void, more: { hidden?: () => boolean } = {}) => button({ icon, class: "flat", onClick, ...more });
  const aligned = (a: Align) => (value("align", wordy) ?? (all().some((s) => s.kind === "text") ? "left" : "center")) === a;

  /** What's in the words' box: they can be typed in one shape at a time. */
  const typing = () => {
    const s = one();
    return s && (s.kind === "text" || shaped(s)) && !(s.kind === "path" && open(s.d ?? "")) ? s : undefined;
  };

  return scroll(
    { w: 236, class: "side panel" },
    vstack(
      { gap: 14, padding: 12 },
      label({
        text: () => {
          const s = one();
          if (s) return `${s.kind === "text" ? "Text" : s.kind === "group" ? "Group" : s.kind === "image" ? "Picture" : s.kind === "art" ? "SVG part" : "Shape"}, ${Math.round(s.w)} × ${Math.round(s.h)}`;
          return none() ? "Next shape" : `${o.selected().length} selected`;
        },
        weight: "bold",
      }),
      row(
        { hidden: () => typing() === undefined },
        "Words",
        textArea({ h: 76, control: o.words, onKey: (e) => e.key === "Escape" && o.onWordsDone(), placeholder: "Type here", value: () => typing()?.text ?? "", onChange: (text) => text !== (typing()?.text ?? "") && o.onLook({ text }, "words") }),
      ),
      row({ hidden: () => !fills() }, "Fill", colours(PALE, () => (none() ? o.look().fill : (value("fill", shaped) ?? "none")), (fill, run) => o.onLook({ fill }, run))),
      row(
        { hidden: () => !lines() },
        "Line",
        colours(STRONG, () => (none() ? o.look().stroke : (value("stroke", shaped) ?? "none")), (stroke, run) => o.onLook({ stroke }, run)),
        hstack(
          { gap: 6 },
          select({ options: () => withNow(WIDTHS, width()).map((w) => `${w} px`), value: () => `${width()} px`, onChange: (w) => o.onLook({ strokeWidth: parseFloat(w) }), grow: 1 }),
          select({ options: DASHES.map(([n]) => n), value: () => nameOf(DASHES, none() ? o.look().dash : (value("dash", shaped) ?? "solid")), onChange: (n) => o.onLook({ dash: chosen(DASHES, n) }), grow: 1 }),
        ),
        select({
          hidden: () => !all().some((s) => s.kind === "path" && open(s.d ?? "")),
          options: ARROWS.map(([n]) => n),
          value: () => nameOf(ARROWS, value("arrow", shaped) ?? "none"),
          onChange: (n) => o.onLook({ arrow: chosen(ARROWS, n) }),
        }),
      ),
      row(
        { hidden: () => !all().some((s) => s.kind === "rect") },
        "Corners",
        slider({ min: 0, max: 60, value: () => value("radius", (s) => s.kind === "rect") ?? 0, onChange: (radius) => o.onLook({ radius }, "corners") }),
      ),
      row(
        { hidden: () => !none() && !all().some(wordy) },
        "Text",
        colours(STRONG.slice(1), () => (none() ? o.look().textColor : (value("textColor", wordy) ?? "#1e1e1e")), (textColor, run) => o.onLook({ textColor }, run)),
        hstack(
          { gap: 6, align: "center" },
          select({ options: () => withNow(SIZES, size()).map((v) => `${v} px`), value: () => `${size()} px`, onChange: (v) => o.onLook({ textSize: parseFloat(v) }), grow: 1 }),
          button({ icon: "bold", hidden: none, class: () => (value("bold", wordy) ? "tool on" : "tool"), onClick: () => o.onLook({ bold: !value("bold", wordy) }) }),
        ),
        hstack(
          { hidden: none },
          buttonGroup(
            {},
            ...(["left", "center", "right"] as const).map((a, i) => ({
              icon: ["align-left", "align-center", "align-right"][i]!, class: () => (aligned(a) ? "on" : ""), onClick: () => o.onLook({ align: a }),
            })),
          ),
        ),
      ),
      row(
        { hidden: none },
        "Opacity",
        slider({ min: 5, max: 100, value: () => Math.round((o.selected()[0]?.opacity ?? 1) * 100), onChange: (v) => o.onLook({ opacity: v / 100 }, "opacity") }),
      ),
      row(
        { hidden: none },
        "Arrange",
        hstack(
          { gap: 2, wrap: true },
          act("bring-to-front", () => o.restack("front")),
          act("arrow-up", () => o.restack("forward")),
          act("arrow-down", () => o.restack("backward")),
          act("send-to-back", () => o.restack("back")),
          act("copy", o.duplicate),
          act("trash-2", o.remove),
          act("group", o.group, { hidden: () => o.selected().length < 2 }),
          act("ungroup", o.ungroup, { hidden: () => !o.selected().some((s) => s.kind === "group") }),
        ),
        hstack(
          { gap: 2, hidden: () => o.selected().length < 2 },
          act("align-start-vertical", () => o.align("left")),
          act("align-center-vertical", () => o.align("centre")),
          act("align-end-vertical", () => o.align("right")),
          act("align-start-horizontal", () => o.align("top")),
          act("align-center-horizontal", () => o.align("middle")),
          act("align-end-horizontal", () => o.align("bottom")),
        ),
      ),
      row({ hidden: () => !none() }, "Paper", colours(PAPERS, o.paper, (c) => o.onPaper(c))),
    ),
  );
}
