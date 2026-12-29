import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { cascade } from "../src/cascade.ts";
import { ALL, SECTIONS } from "../src/catalog.ts";
import {
  type Control, controlFor, convert, isSize, parseFont, printFont, printSizes, shortest, shownColor, titleBarHeight, typedSize, variableControl, withAlpha,
} from "../src/controls.ts";
import { iconsFor } from "../src/icons.ts";
import { writeBackground, writeOutlines, writeShadows } from "../src/layers.ts";
import { mistakeIn, partRows } from "../src/rows.ts";
import { rules } from "../src/rules.ts";
import { mistakeRanges } from "../src/sheet.ts";
import { printTransitions } from "../src/values.ts";

const SYSTEM = readFileSync(new URL("../../../crates/compositor/src/system.css", import.meta.url), "utf8");
const vars: Record<string, string> = { "--accent": "#d9480f", "--radius": "6px", "--pad": "var(--radius)", "--loop": "var(--loop)" };
const lookup = (n: string) => vars[n];
const kind = (name: string, value: string) => controlFor(name, value, lookup).kind;

/** What a control that's changed to what it shows writes. */
function written(c: Control): string | null {
  if (c.kind === "sizes") return printSizes(c.sizes);
  if (c.kind === "font") return printFont(c.font);
  if (c.kind === "choice") return c.value;
  if (c.kind === "background") return writeBackground(c.background);
  if (c.kind === "shadows") return writeShadows(c.shadows);
  if (c.kind === "outlines") return writeOutlines(c.outlines);
  if (c.kind === "transitions") return c.transitions.length === 0 ? "none" : printTransitions(c.transitions);
  return null;
}

test("each kind of value has its control", () => {
  assert.equal(kind("color", "var(--accent)"), "color");
  assert.equal(kind("border-color", "tomato"), "color");
  assert.equal(kind("background", "#fff"), "background");
  assert.equal(kind("background", "linear-gradient(red, blue)"), "background");
  assert.equal(kind("background", "none"), "background");
  assert.equal(kind("box-shadow", "0 1px 2px #0003"), "shadows");
  assert.equal(kind("text-shadow", "none"), "shadows");
  assert.equal(kind("text-outline", "2px red"), "outlines");
  assert.equal(kind("transition", "all 100ms"), "transitions");
  assert.equal(kind("padding", "4px 8px"), "sizes");
  assert.equal(kind("border-radius", "var(--radius)"), "sizes");
  assert.equal(kind("border-style", "hidden"), "choice");
  assert.equal(kind("font-weight", "650"), "choice");
  assert.equal(kind("background-clip", "text"), "choice");
  assert.equal(kind("font-family", '"Space Mono", monospace'), "font");
  assert.equal(kind("background-grain", "none"), "grain");
});

test("a value a control can't show is text", () => {
  for (const [name, value] of [
    ["color", "reddish"],
    ["color", "var(--radius)"],
    ["background", "linear-gradient(#fff, #fff) padding-box, linear-gradient(red, blue) border-box"],
    ["background", "linear-gradient(red)"],
    ["padding", "1px 2px 3px 4px 5px"],
    ["padding", "1px 1rem"],
    ["padding", "var(--pad) 2px"],
    ["padding", "calc(1px + 2px)"],
    ["height", "-1px"],
    ["height", "50%"],
    ["border-style", "dotted"],
    ["font-weight", "950"],
    ["font-weight", "var(--w)"],
    ["font-family", '"A", "B", serif'],
    ["font-family", "var(--font)"],
    ["background-grain", "2"],
    ["background-grain", "lots"],
    ["box-shadow", "0 red"],
    ["text-shadow", "inset 0 1px 2px red"],
    ["transition", "all 100ms cubic-bezier(0, 0, 1, 1)"],
  ] as const) {
    assert.equal(kind(name, value), "text", `${name}: ${value}`);
  }
});

test("every effect in the preview can be made with controls, without typing CSS", () => {
  const sheet = readFileSync(new URL("../src/style.css", import.meta.url), "utf8");
  const decls = rules(sheet).filter((r) => r.selectors.some((s) => s.text.startsWith(".fx-"))).flatMap((r) => r.decls);
  const names = new Set(decls.map((d) => d.name));
  for (const name of ["background", "background-grain", "box-shadow", "text-shadow", "text-outline"]) assert.ok(names.has(name), name);
  for (const d of decls) assert.notEqual(kind(d.name, d.value), "text", `${d.name}: ${d.value}`);
});

test("every property has a control or text before it has a value, as after", () => {
  assert.deepEqual(ALL.filter((name) => kind(name, "") === "text"), [
    "border-image", "border-top", "border-right", "border-bottom", "border-left", "outline",
  ]);
  // What the built-in sheet says, as it's shown, is written back as the same.
  const c = cascade({ builtin: SYSTEM, sheet: "", target: "system" });
  let seen = 0;
  for (const theme of ["light", "dark"] as const) {
    for (const part of SECTIONS.flatMap((s) => s.parts)) {
      for (const r of partRows({ cascade: c, rules: [], scope: "both", theme }, part)) {
        const look = (n: string) => c.variable(n, theme);
        const control = controlFor(r.name, r.value, look);
        const back = written(control);
        if (back === null) continue;
        seen++;
        assert.deepEqual(controlFor(r.name, back, look), control, `${r.name}: ${r.value}`);
      }
    }
  }
  assert.ok(seen > 50, `${seen}`);
});

test("sizes keep their unit and say no more sides than they need", () => {
  const sizes = (text: string) => {
    const c = controlFor("padding", text, lookup);
    return c.kind === "sizes" ? c.sizes : null;
  };
  assert.deepEqual(sizes("0 1.5rem"), { numbers: [0, 1.5], unit: "rem" });
  assert.equal(printSizes(sizes("0 1.5rem")!), "0 1.5rem");
  assert.deepEqual(sizes("var(--radius)"), { variable: "--radius" });
  assert.equal(printSizes({ variable: "--radius" }), "var(--radius)");
  assert.deepEqual([shortest([1, 1, 1, 1]), shortest([1, 2, 1, 2]), shortest([1, 2, 3, 2]), shortest([1, 2, 1, 3]), shortest([])], [
    [1], [1, 2], [1, 2, 3], [1, 2, 1, 3], [],
  ]);
  assert.deepEqual([convert(24, "px", "rem"), convert(1.5, "rem", "px"), convert(7, "px", "px")], [1.5, 24, 7]);
  assert.deepEqual(typedSize(" 2rem", "px"), { n: 2, unit: "rem" });
  assert.deepEqual(typedSize("-.5", "px"), { n: -0.5, unit: "px" });
  assert.equal(typedSize("var(--radius)", "px"), null);
  const most = (name: string) => {
    const c = controlFor(name, "");
    return c.kind === "sizes" ? [c.most, c.negative] : null;
  };
  assert.deepEqual([most("border-radius"), most("font-size"), most("outline-offset")], [[4, false], [1, false], [1, true]]);
});

test("a variable's control goes by what it comes to", () => {
  const of = (v: string, name = "--mine") => variableControl(name, v, lookup).kind;
  assert.deepEqual([of("#abc"), of("var(--accent)"), of("6px"), of("var(--radius)"), of("0 1px 2px red"), of("var(--loop)"), of("var(--none)")], [
    "color", "color", "sizes", "sizes", "text", "text", "text",
  ]);
  assert.deepEqual([isSize("6px"), isSize("1px 2px"), isSize("#fff")], [true, false, false]);
});

test("a font is its name and a fallback", () => {
  assert.deepEqual(parseFont('"DejaVu Sans Mono", monospace'), { family: "DejaVu Sans Mono", fallback: "monospace" });
  assert.deepEqual(parseFont("serif"), { family: null, fallback: "serif" });
  assert.deepEqual(parseFont("Inter"), { family: "Inter", fallback: "sans-serif" });
  assert.equal(printFont({ family: "Space Mono", fallback: "monospace" }), '"Space Mono", monospace');
  assert.equal(printFont({ family: null, fallback: "serif" }), "serif");
});

test("a picked colour keeps the alpha the value had, unless that hid it", () => {
  assert.deepEqual(shownColor("#0008"), { rgb: "#000000", alpha: "88" });
  assert.deepEqual(shownColor("tomato"), { rgb: "#ff6347", alpha: "" });
  assert.deepEqual([shownColor("currentcolor"), shownColor("6px")], [null, null]);
  assert.equal(withAlpha("#ff0000", "88"), "#ff000088");
  assert.equal(withAlpha("#ff0000", "00"), "#ff0000");
  assert.equal(withAlpha("var(--accent)", "88"), "var(--accent)");
  assert.equal(withAlpha("oklch(66.5% 0.158 247)", "80"), "oklch(66.5% 0.158 247 / 50.2%)");
  assert.equal(withAlpha("oklch(66.5% 0.158 247 / 20%)", "80"), "oklch(66.5% 0.158 247 / 20%)", "it has its own");
  assert.equal(withAlpha("rgb(255, 0, 0)", "80"), "#ff000080", "commas and a slash don't mix");
  assert.equal(withAlpha("oklch(66.5% 0.158 247)", ""), "oklch(66.5% 0.158 247)");
});

test("a mistake is shown at the row it's in", () => {
  const sheet = "button { color: reddish; height: 3px }";
  const mistakes = [{ line: 1, col: 17, message: "isn't a colour" }];
  const view = { cascade: cascade({ builtin: "", sheet, target: "system" }), rules: rules(sheet), scope: "both", theme: "light" } as const;
  const button = SECTIONS.find((s) => s.id === "button")!.parts[0]!;
  const found = partRows(view, button).map((r) => [r.name, mistakeIn(r, mistakes, mistakeRanges(sheet, mistakes))]);
  assert.deepEqual(found, [["color", "isn't a colour"], ["height", null]]);
});

test("a variable that names an icon gets the icon picker, whatever it says", () => {
  const of = (name: string, v: string) => variableControl(name, v, () => undefined);
  assert.deepEqual(of("--disclosure-icon", "chevron-right"), { kind: "icon", name: "chevron-right" });
  assert.deepEqual(of("--disclosure-icon-open", "red"), { kind: "icon", name: "red" });
  assert.equal(of("--mine", "chevron-right").kind, "text");
});

test("the icon picker finds icons by words in any order, the likely ones first", () => {
  const all = ["arrow-down", "bug", "chevron-down", "chevron-right", "circle-chevron-right"];
  assert.deepEqual(iconsFor(all, " "), ["chevron-right", "chevron-down", "arrow-down", "circle-chevron-right", "bug"]);
  assert.deepEqual(iconsFor(all, "right Chev"), ["chevron-right", "circle-chevron-right"]);
  assert.deepEqual(iconsFor(all, "nope"), []);
});

test("a sample title bar is as tall as the compositor draws one", () => {
  assert.equal(titleBarHeight("44px"), 44);
  assert.equal(titleBarHeight("2rem"), 32);
  assert.equal(titleBarHeight("4px"), 19, "never shorter than its title");
  assert.equal(titleBarHeight("500px"), 120);
  assert.equal(titleBarHeight("calc(1rem + 2px)"), 28);
  assert.equal(titleBarHeight(undefined), 28);
});
