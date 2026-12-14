import assert from "node:assert/strict";
import { test } from "node:test";

import {
  applySplice,
  isColor,
  mistakeRanges,
  removeVariable,
  resolve,
  setVariable,
  splitHex,
  valueIn,
  variableValues,
  variables,
} from "../src/sheet.ts";

const SHEET = `/* :root { --not: #000; } is a comment */
:root {
  --accent: #ffa733;
  --radius: 3px;
}
button { color: var(--text); }
@dark {
  :root { --accent: #ff8800; --text: "x;y"; }
}
@media (prefers-color-scheme: light) { :root { --text: #111 } }
`;

test("variables are read from :root blocks, by theme, skipping comments", () => {
  const vs = variables(SHEET);
  assert.deepEqual(
    vs.map((v) => [v.name, v.value, v.scope]),
    [
      ["--accent", "#ffa733", "both"],
      ["--radius", "3px", "both"],
      ["--accent", "#ff8800", "dark"],
      ["--text", '"x;y"', "dark"],
      ["--text", "#111", "light"],
    ],
  );
  const values = variableValues(SHEET);
  assert.equal(valueIn(values.get("--accent"), "dark"), "#ff8800");
  assert.equal(valueIn(values.get("--accent"), "light"), "#ffa733");
  assert.equal(valueIn(values.get("--text"), "light"), "#111");
  assert.equal(values.get("--not"), undefined);
});

test("positions count characters, not UTF-16 units", () => {
  const css = ":root { /* 🎨 */ --a: red; }";
  const [a] = variables(css);
  assert.equal(Array.from(css).slice(a!.valueStart, a!.valueEnd).join(""), "red");
});

test("setting a variable changes its declaration in that scope", () => {
  const set = (css: string, name: string, value: string, scope: "both" | "light" | "dark") =>
    applySplice(css, setVariable(css, name, value, scope));
  const out = set(SHEET, "--accent", "#d9480f", "both");
  assert.ok(out.includes("  --accent: #d9480f;\n  --radius"));
  assert.ok(out.includes(":root { --accent: #ff8800;"), "the dark one is left alone");
  assert.ok(set(SHEET, "--accent", "#123456", "dark").includes(":root { --accent: #123456; --text"));
});

test("a new variable joins the scope's first :root block, as its others are written", () => {
  const set = (css: string, name: string, value: string, scope: "both" | "light" | "dark") =>
    applySplice(css, setVariable(css, name, value, scope));
  assert.ok(set(SHEET, "--focus", "red", "both").includes("  --radius: 3px;\n  --focus: red;\n}"));
  assert.ok(set(SHEET, "--focus", "red", "dark").includes('--text: "x;y"; --focus: red; }'));
  // The last declaration left open gets its `;`.
  assert.equal(set(":root { --a: 1 }", "--b", "2", "both"), ":root { --a: 1; --b: 2; }");
  assert.equal(set(":root {\n  --a: 1\n}\n", "--b", "2", "both"), ":root {\n  --a: 1;\n  --b: 2;\n}\n");
  assert.equal(set(":root {}", "--b", "2", "both"), ":root { --b: 2; }");
});

test("without a :root block for the scope, one is added at the end", () => {
  const set = (css: string, name: string, value: string, scope: "both" | "light" | "dark") =>
    applySplice(css, setVariable(css, name, value, scope));
  assert.equal(set("", "--a", "1", "both"), ":root {\n  --a: 1;\n}\n");
  assert.equal(set("button { }", "--a", "1", "dark"), "button { }\n\n@dark {\n  :root {\n    --a: 1;\n  }\n}\n");
  // A :root mentioned only in a comment isn't a block.
  assert.equal(set("/* :root { } */\n", "--a", "1", "both"), "/* :root { } */\n\n:root {\n  --a: 1;\n}\n");
});

test("removing a variable takes its line when it's alone there", () => {
  const remove = (css: string, name: string, scope: "both" | "light" | "dark") => {
    const s = removeVariable(css, name, scope);
    return s ? applySplice(css, s) : null;
  };
  assert.ok(remove(SHEET, "--radius", "both")!.includes("  --accent: #ffa733;\n}\n"));
  assert.ok(remove(SHEET, "--accent", "dark")!.includes(':root { --text: "x;y"; }'));
  assert.equal(remove(SHEET, "--nothing", "both"), null);
});

test("mistakes mark what they're in, from their column", () => {
  const css = "label {\n  colour: #fff; color: reddish }\nbutton {\n  color:\n}";
  const marked = (ranges: [number, number][]) => ranges.map(([a, b]) => css.slice(a, b));
  assert.deepEqual(
    marked(
      mistakeRanges(css, [
        { line: 2, col: 3, message: "" },
        { line: 2, col: 24, message: "" },
        { line: 4, col: 9, message: "" },
      ]),
    ),
    ["colour: #fff", "reddish", "color:"],
  );
  // A mistake on an empty line marks a character, never nothing.
  const [[a, b]] = mistakeRanges("a {\n\n}", [{ line: 2, col: 1, message: "" }]) as [[number, number]];
  assert.ok(b > a);
});

test("colours, hex parts and var() chains", () => {
  assert.ok(isColor("#abc") && isColor("#00000038") && isColor("rgb(1, 2, 3)"));
  assert.ok(!isColor("3px") && !isColor("var(--x)"));
  assert.deepEqual(splitHex("#0008"), { rgb: "#000000", alpha: "88" });
  assert.deepEqual(splitHex("#FFA733"), { rgb: "#ffa733", alpha: "" });
  assert.equal(splitHex("red"), null);
  const vars: Record<string, string> = { "--a": "var(--b)", "--b": "#123", "--loop": "var(--loop)" };
  assert.equal(resolve("var(--a)", (n) => vars[n]), "#123");
  assert.equal(resolve("var(--none, #fff)", (n) => vars[n]), "#fff");
  assert.equal(resolve("var(--loop)", (n) => vars[n]), "var(--loop)");
});
