import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { rules, setDeclaration } from "../src/rules.ts";
import { applySplice, variableValues } from "../src/sheet.ts";
import {
  parseColor,
  parseGradient,
  parseLayers,
  parseLengths,
  parseOutlines,
  parseShadows,
  parseTransitions,
  parseValue,
  printColor,
  printGradient,
  printLayers,
  printShadows,
  printValue,
  rgbaColor,
} from "../src/values.ts";

const source = (path: string) => readFileSync(new URL(`../../../crates/compositor/src/${path}`, import.meta.url), "utf8");
const SYSTEM = source("system.css");
const rgba = (text: string) => {
  const c = parseColor(text);
  return c?.type === "literal" ? c.rgba : null;
};
/** `text` parsed as `prop`'s value and printed again, or null if it's kept as text. */
const again = (prop: string, text: string) => {
  const v = parseValue(prop, text);
  return v.type === "raw" ? null : printValue(v);
};

test("the built-in sheet's values print as they were written", () => {
  const raw = new Set<string>();
  const vars = variableValues(SYSTEM);
  const lookup = (n: string) => vars.get(n)?.both;
  let css = SYSTEM;
  for (const r of rules(SYSTEM)) {
    for (const d of r.decls) {
      if (d.name.startsWith("--")) continue;
      const v = parseValue(d.name, d.value, lookup);
      if (v.type === "raw") raw.add(d.name);
      const printed = printValue(v);
      assert.equal(printed, v.type === "raw" ? d.value : d.value.replace(/\s+/g, " "));
      css = applySplice(css, setDeclaration(css, r.selectors[0]!.selector!, r.scope, d.name, printed));
    }
  }
  // Those without a parser yet, and nothing else.
  assert.deepEqual([...raw].sort(), ["border-bottom", "border-left", "border-right", "border-top", "font-family", "font-weight"]);
  assert.equal(css.replace(/\s+/g, " "), SYSTEM.replace(/\s+/g, " "));
});

test("colours are read in every form, with what they come to", () => {
  assert.deepEqual(rgba("#0f08"), [0, 255, 0, 136]);
  assert.deepEqual(rgba("#FFA733"), [255, 167, 51, 255]);
  assert.deepEqual(rgba("transparent"), [0, 0, 0, 0]);
  assert.deepEqual(rgba("rgb(255, 0, 0, 50%)"), [255, 0, 0, 128]);
  assert.deepEqual(rgba("rgb(100% none 0 / 0.5)"), [255, 0, 0, 128]);
  assert.deepEqual(rgba("hsl(120, 100%, 25%)"), [0, 128, 0, 255]);
  assert.deepEqual(rgba("hsl(0.5turn 100 50)"), [0, 255, 255, 255]);
  for (const bad of ["#12", "#ggg", "reddish", "rgb(1, 2)", "rgb(1, 2%, 3)", "hsl(1, 2, 3)", "rgb(1 2 3 4)", "", "3px"]) {
    assert.equal(parseColor(bad), null, bad);
  }
  assert.deepEqual(parseColor("var(--a, var(--b, red))"), {
    type: "var",
    name: "--a",
    fallback: { type: "var", name: "--b", fallback: { type: "literal", text: "red", rgba: [255, 0, 0, 255] } },
  });
  assert.equal(parseColor("var(--a, 3px)"), null);
  for (const c of ["Red", "rgb(1 2 3 / 4%)", "var(--a, var(--b, red))", "currentcolor"]) assert.equal(printColor(parseColor(c)!), c);
  assert.deepEqual([rgbaColor(1, 2, 255, 255), rgbaColor(0, 0, 0, 8)].map(printColor), ["#0102ff", "#00000008"]);
});

test("the named colours are the compositor's", () => {
  const named = [...source("css_color.rs").matchAll(/\("([a-z]+)", \[0x(..), 0x(..), 0x(..)\]\)/g)];
  assert.equal(named.length, 148);
  for (const [, name, ...hex] of named) assert.deepEqual(rgba(name!), [...hex.map((h) => parseInt(h, 16)), 255], name);
});

test("lengths are numbers with units, or calc() and var() as written", () => {
  assert.deepEqual(parseLengths("0 -0.5rem", 2, true), [
    { type: "number", n: 0, unit: "" },
    { type: "number", n: -0.5, unit: "rem" },
  ]);
  assert.equal(again("border-radius", "0 calc(var(--r) - 1px)  .5px"), "0 calc(var(--r) - 1px) 0.5px");
  assert.equal(again("outline-offset", "-2px"), "-2px");
  for (const bad of ["-1px", "1em", "1px 2px 3px 4px 5px", "auto", ""]) assert.equal(again("padding", bad), null, bad);
  assert.equal(again("height", "1px 2px"), null);
});

test("shadows take their parts in any order, and print in one", () => {
  const two = parseShadows("#0004 0 2px 4px INSET, 1px 2px")!;
  assert.deepEqual(two.map((s) => [s.inset, s.blur, s.spread, s.color && printColor(s.color)]), [
    [true, { type: "number", n: 4, unit: "px" }, null, "#0004"],
    [false, null, null, null],
  ]);
  assert.equal(printShadows(two), "inset 0 2px 4px #0004, 1px 2px");
  assert.deepEqual(parseShadows("none"), []);
  assert.equal(printShadows([]), "none");
  // A spread needs a blur before it.
  assert.equal(printShadows([{ ...two[1]!, spread: { type: "number", n: 3, unit: "px" } }]), "1px 2px 0 3px");
  for (const bad of ["1px", "1px 2px -3px", "1px 2px red blue", "1px 2px inset inset", "1px 2px, ", "0 0, 0 0, 0 0, 0 0, 0 0", "1px 2px wide"]) {
    assert.equal(again("box-shadow", bad), null, bad);
  }
  assert.equal(again("text-shadow", "0 0 12px 1px #ff00ff, 0 0 2px #f0f"), "0 0 12px 1px #ff00ff, 0 0 2px #f0f");
  assert.equal(again("text-shadow", "inset 0 0 red"), null);
});

test("a variable in a shadow is a colour unless it's known to be a length", () => {
  const vars: Record<string, string> = { "--blur": "var(--b)", "--b": "4px", "--loop": "var(--loop)" };
  const [s] = parseShadows("0 0 var(--blur) var(--c)", (n) => vars[n])!;
  assert.deepEqual([s!.blur, s!.color], [{ type: "expr", text: "var(--blur)" }, { type: "var", name: "--c", fallback: null }]);
  assert.equal(parseShadows("0 0 var(--blur) var(--c)"), null);
  assert.deepEqual(parseShadows("0 0 var(--x, 2px) red")![0]!.blur, { type: "expr", text: "var(--x, 2px)" });
  // Nor is one in a gradient: there it's a hint, or a mistake.
  assert.equal(parseGradient("linear-gradient(red, var(--b), blue)", (n) => vars[n])!.stops[1]!.type, "hint");
  assert.equal(parseGradient("linear-gradient(red, var(--b))", (n) => vars[n]), null);
  assert.equal(parseValue("color", "var(--b)", (n) => vars[n]).type, "raw");
  assert.equal(parseShadows("0 0 var(--loop)", (n) => vars[n])![0]!.color?.type, "var");
});

test("text outlines are a width and a colour", () => {
  assert.equal(again("text-outline", "#b91c1c 2px, 3px"), "2px #b91c1c, 3px");
  assert.deepEqual(parseOutlines("none"), []);
  for (const bad of ["0 red", "-1px red", "red", "1px 2px red", "1px solid red"]) assert.equal(again("text-outline", bad), null, bad);
});

test("gradients keep their shape, colour space, stops and hints", () => {
  const g = parseGradient("repeating-linear-gradient(to right in oklab, #f97316 0 9px, 30%, var(--c) 100%)")!;
  assert.deepEqual([g.kind, g.repeating, g.shape, g.space, g.stops.map((s) => s.type)], [
    "linear",
    true,
    "to right",
    "oklab",
    ["color", "hint", "color"],
  ]);
  for (const text of [
    "repeating-linear-gradient(to right in oklab, #f97316 0 9px, 30%, var(--c) 100%)",
    "linear-gradient(red, blue)",
    "linear-gradient(0.25turn, red, blue)",
    "linear-gradient(red 1rem, blue calc(var(--x) * 2))",
    "radial-gradient(circle at 30% 20%, white, transparent 60%)",
    "radial-gradient(40px 20px at left 10px top 5px, red, blue)",
    "conic-gradient(from 45deg at center, red 0.25turn, 90deg, blue 50%)",
    "conic-gradient(in oklch, red, yellow, red)",
  ]) {
    assert.equal(printGradient(parseGradient(text)!), text);
  }
  assert.equal(printGradient(parseGradient("linear-gradient(in oklch shorter hue 45deg, red, blue)")!), "linear-gradient(45deg in oklch, red, blue)");
  for (const bad of [
    "linear-gradient(red)",
    "linear-gradient(red, blue,)",
    "linear-gradient(, red, blue)",
    "linear-gradient(sideways, red, blue)",
    "linear-gradient(to top top, red, blue)",
    "linear-gradient(in hsl, red, blue)",
    "linear-gradient(in oklch longer hue, red, blue)",
    "linear-gradient(red, 10%, 20%, blue)",
    "linear-gradient(red, blue, 20%)",
    "linear-gradient(red 1px 2px 3px, blue)",
    "conic-gradient(red 3px, blue)",
    "conic-gradient(red calc(1px + 2px), blue)",
    "radial-gradient(square, red, blue)",
    `linear-gradient(${Array(17).fill("red").join(", ")})`,
    "url(x.png)",
  ]) {
    assert.equal(parseGradient(bad), null, bad);
  }
});

test("backgrounds are up to two layers, the colour under the last", () => {
  const layers = parseLayers("linear-gradient(red, blue), linear-gradient(red, blue) #123")!;
  assert.deepEqual(layers.map((l) => l.color && printColor(l.color)), [null, "#123"]);
  // A colour before its gradient prints after it.
  assert.equal(printLayers(parseLayers("#123 linear-gradient(red, blue)")!), "linear-gradient(red, blue) #123");
  for (const text of [
    "red",
    "none",
    "linear-gradient(white, white) padding-box, linear-gradient(90deg, red, blue) border-box",
  ]) {
    assert.equal(again("background", text), text);
  }
  for (const bad of [
    "red, blue",
    "linear-gradient(red, blue) red, linear-gradient(red, blue)",
    "linear-gradient(red, blue) padding-box",
    "linear-gradient(red, blue) border-box, linear-gradient(red, blue) padding-box",
    "red blue",
    "url(x.png)",
    "red no-repeat",
    "none, none",
  ]) {
    assert.equal(again("background", bad), null, bad);
  }
  assert.equal(again("background-image", "linear-gradient(red, blue)"), "linear-gradient(red, blue)");
  assert.equal(again("background-image", "red"), null);
});

test("transitions are a property, a time and an easing, in any order", () => {
  assert.deepEqual(parseTransitions("background-color 200ms ease-in-out, 0.07s color 0s"), [
    { property: "background-color", ms: 200, ease: "ease-in-out" },
    { property: "color", ms: 70, ease: null },
  ]);
  assert.equal(again("transition", "0.3s"), "300ms");
  assert.equal(again("transition", "none"), "none");
  for (const bad of ["width 1s", "color 1s 1s", "color -1s", "none, color 1s", "color 1s cubic-bezier(0, 0, 1, 1)", "color,", "ease linear"]) {
    assert.equal(again("transition", bad), null, bad);
  }
});

test("what can't be parsed is kept as it was", () => {
  assert.deepEqual(parseValue("color", "reddish"), { type: "raw", text: "reddish" });
  assert.equal(printValue(parseValue("box-shadow", "  1px oops ")), "  1px oops ");
  assert.deepEqual(parseValue("font-family", '"A", serif'), { type: "raw", text: '"A", serif' });
  // As the compositor has it, a comment may come before a value but not in it.
  assert.equal(again("color", "/* was blue */ red"), "red");
  assert.equal(again("color", "red /* was blue */"), null);
});
