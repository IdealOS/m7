import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { cascade } from "../src/cascade.ts";
import { CLASSES, partKey, type Part, SECTIONS, sections, statePart } from "../src/catalog.ts";
import { addable, alike, explainProperty, explainVariable, filtered, isSet, partRows, type Row, sectionIsSet, statesSet, variableRow, type View } from "../src/rows.ts";
import { fits, parseSelector, printSelector, removeDeclaration, rules, type Scope, setDeclaration } from "../src/rules.ts";
import { applySplice, resolve, setVariable } from "../src/sheet.ts";

const SYSTEM = readFileSync(new URL("../../../crates/compositor/src/system.css", import.meta.url), "utf8");
const PARTS = SECTIONS.flatMap((s) => s.parts);
const part = (selector: string): Part => PARTS.find((p) => printSelector(p.selector) === selector)!;

function view(sheet: string, more: { scope?: Scope; theme?: "light" | "dark"; target?: "system" | "app"; builtin?: string } = {}): View {
  const { scope = "both", theme = "light", target = "system", builtin = SYSTEM } = more;
  return { cascade: cascade({ builtin, sheet, target }), rules: rules(sheet), scope, theme };
}
const row = (v: View, selector: string, name: string): Row | undefined => partRows(v, part(selector)).find((r) => r.name === name);
const variable = (v: View, name: string) => variableRow(v, name, (x) => resolve(x, (n) => v.cascade.variable(n, v.theme)));

test("the catalog has every element the built-in sheet styles, once", () => {
  const keys = PARTS.map((p) => partKey(p.selector));
  assert.equal(new Set(keys).size, keys.length);
  for (const r of rules(SYSTEM)) for (const w of r.selectors) assert.ok(keys.includes(partKey(w.selector!)), w.text);
  assert.equal(new Set(SECTIONS.map((s) => s.id)).size, SECTIONS.length);
});

test("each part has the states the built-in sheet has rules for, and reads the properties it sets", () => {
  // Said by a rule it shares with a text field, but a text area's height is its own.
  const unread = new Set(["text_area height"]);
  for (const r of rules(SYSTEM)) {
    for (const w of r.selectors) {
      const p = PARTS.find((x) => partKey(x.selector) === partKey(w.selector!))!;
      if (w.selector!.state) assert.ok(p.states.includes(w.selector!.state), w.text);
      const names = partRows(view("", { theme: r.scope === "dark" ? "dark" : "light" }), p).map((x) => x.name);
      for (const d of r.decls) {
        if (d.name.startsWith("--") || w.selector!.state) continue;
        assert.equal(names.includes(d.name), !unread.has(`${p.selector.kind} ${d.name}`), `${w.text} ${d.name}`);
      }
    }
  }
});

test("every property of every part can be set, in each theme, changed and taken out, and shows so", () => {
  for (const target of ["system", "app"] as const) {
    for (const s of sections([], target)) {
      for (const p of s.parts) {
        for (const scope of ["both", "light", "dark"] as const) {
          let css = "label { color: red; }\n";
          for (const name of p.reads) {
            const theme = scope === "dark" ? "dark" : "light";
            const at = () => partRows(view(css, { scope, theme, target }), p).find((r) => r.name === name);
            const before = at();
            const was = css;
            css = applySplice(css, setDeclaration(css, p.selector, scope, name, "inherit"));
            assert.deepEqual([at()?.value, at()?.origin], ["inherit", "here"], `${printSelector(p.selector)} ${name}`);
            css = applySplice(css, setDeclaration(css, p.selector, scope, name, "unset"));
            assert.equal(at()?.value, "unset");
            css = applySplice(css, removeDeclaration(css, p.selector, scope, name)!);
            assert.equal(at()?.value, before?.value);
            assert.equal(at()?.own ?? null, null);
            css = was;
          }
        }
      }
    }
  }
});

test("a row says where its value is from", () => {
  const sheet = `button { height: 30px }
button, select { gap: 9px }
.primary:hover { color: red }
@dark { button { gap: 1px } }`;
  const v = view(sheet);
  assert.equal(row(v, "button", "height")!.origin, "here");
  assert.equal(row(v, "button", "border-width")!.origin, "builtin");
  assert.deepEqual(row(v, "button", "border-width")!.source!.rule.selectors.map((w) => w.text), ["button", "select", "menu"]);
  // The main action is a button too, so the button's rule reaches it.
  assert.equal(row(v, ".primary", "height")!.origin, "elsewhere");
  assert.equal(row(v, ".primary", "height")!.own, null);
  assert.deepEqual(row(v, "select", "gap")!.shared, ["button"]);
  // A button with two classes has both's.
  assert.equal(row(v, ".segment-first", "border-width")!.value, "0");
  // The dark rule wins there, over what the sheet says for both.
  const dark = row(view(sheet, { theme: "dark" }), "button", "gap")!;
  assert.deepEqual([dark.value, dark.origin, dark.beaten], ["1px", "elsewhere", true]);
  assert.match(explainProperty(dark, "both", () => "this sheet"), /^The sheet says 9px, but button in this sheet for the dark theme wins\. Choose Dark only/);
  assert.deepEqual(statesSet(v.rules, part(".primary")), ["hover"]);
  assert.ok(isSet(v.rules, part(".primary")));
  assert.ok(!isSet(v.rules, part("menu")));
});

test("a more specific built-in rule beats the system's edits, and an app's beat it", () => {
  const sheet = "button { border-width: 4px }";
  const segment = (target: "system" | "app") => row(view(sheet, { target }), ".segment", "border-width")!;
  assert.deepEqual([segment("system").value, segment("system").origin], ["0", "builtin"]);
  assert.deepEqual([segment("app").value, segment("app").origin], ["4px", "elsewhere"]);
});

test("what's set that a part doesn't read shows, and what it reads can be added", () => {
  const v = view(".slider-track { color: red; border-top-left-radius: 2px }");
  const rows = partRows(v, part(".slider-track"), ["border-radius"]);
  assert.deepEqual(rows.map((r) => [r.name, r.value]), [["height", "4px"], ["border-radius", ""], ["border-top-left-radius", "2px"], ["color", "red"]]);
  assert.deepEqual(addable(part(".slider-track"), rows), []);
  assert.deepEqual(addable(part(".slider-track"), rows.slice(0, 1)), ["border-radius"]);
});

test("a variable shows the value the screen uses in each theme (#891)", () => {
  const css = ":root { --accent: #00ff00; --new: 1px }";
  const light = variable(view(css), "--accent");
  assert.deepEqual([light.value, light.origin, light.beaten], ["#00ff00", "here", false]);
  // The built-in dark value is for that theme alone, so the system's edits for
  // both themes don't reach it.
  const v = view(css, { theme: "dark" });
  const dark = variable(v, "--accent");
  assert.deepEqual([dark.value, dark.origin, dark.beaten, dark.own?.decl.value], ["#ffa733", "builtin", true, "#00ff00"]);
  assert.equal(
    explainVariable(dark, "both", v.cascade.variableSource("--accent", "dark")),
    "The sheet says #00ff00 for both themes, but the built-in sheet's value for the dark theme wins. Choose Dark only to change it there.",
  );
  // Set for the dark theme, it does.
  const set = applySplice(css, setVariable(css, "--accent", "#0000ff", "dark"));
  const after = variable(view(set, { theme: "dark", scope: "dark" }), "--accent");
  assert.deepEqual([after.value, after.origin], ["#0000ff", "here"]);
  // An app's sheet beats the built-in one in both.
  assert.equal(variable(view(css, { theme: "dark", target: "app" }), "--accent").value, "#00ff00");
  assert.equal(variable(v, "--new").value, "1px");
});

test("an app's sheet has no window sections, and its other selectors are Your classes", () => {
  const found = sections(rules(".card { color: red } .card:hover { gap: 1px } label.big, button { gap: 2px } :root { --a: b }"), "app");
  assert.ok(!found.some((s) => s.system || s.parts.some((p) => p.system)));
  const own = found.at(-1)!;
  assert.equal(own.id, CLASSES);
  assert.deepEqual(own.parts.map((p) => printSelector(p.selector)), [".card", "label.big"]);
});

test("a section is marked when the sheet sets something in it", () => {
  const marked = (css: string) => sections(rules(css), "system").filter((s) => sectionIsSet(rules(css), s)).map((s) => s.id);
  assert.deepEqual(marked(""), []);
  assert.deepEqual(marked(":root { --a: 1px } @dark { .list-row:odd { color: red } } .x { gap: 1px }"), ["theme", "list", CLASSES]);
});

test("a state's rows are the Normal state's until the sheet sets its own", () => {
  const button = part("button");
  const at = (sheet: string, theme: "light" | "dark" = "light") => partRows(view(sheet, { theme }), statePart(button, "hover"));
  const of = (rows: Row[], name: string) => rows.find((r) => r.name === name)!;
  // The built-in sheet has a hover background of its own; the width is Normal's.
  assert.equal(of(at(""), "background").origin, "builtin");
  assert.deepEqual([of(at(""), "border-width").value, of(at(""), "border-width").origin], ["1px", "normal-state"]);
  // A state can't set a size, so its sizes aren't listed or offered.
  const names = at("button { font-size: 20px }").map((r) => r.name);
  for (const n of ["height", "padding", "gap", "font-size"]) {
    assert.ok(!names.includes(n), n);
    assert.ok(!addable(statePart(button, "hover"), []).includes(n), n);
  }
  // But one written there shows, to be put right.
  assert.equal(of(at("button:hover { height: 3px }"), "height").origin, "here");
  // Changing one writes the state's rule, and leaves the Normal one be.
  const css = applySplice("button { border-width: 2px }", setDeclaration("button { border-width: 2px }", statePart(button, "active").selector, "both", "border-width", "4px"));
  assert.match(css, /^button \{ border-width: 2px \}\n\nbutton:active \{\n {2}border-width: 4px;\n\}\n$/);
  const active = partRows(view(css), statePart(button, "active")).find((r) => r.name === "border-width")!;
  assert.deepEqual([active.value, active.origin, row(view(css), "button", "border-width")!.value], ["4px", "here", "2px"]);
  assert.deepEqual(statesSet(rules(css), button), ["active"]);
});

test("every state of every part can be styled, and reset", () => {
  for (const p of [...PARTS, ...sections(rules(".card:checked { color: red }"), "app").at(-1)!.parts]) {
    for (const state of p.states) {
      const s = statePart(p, state);
      assert.ok(s.reads.length > 0, `${printSelector(s.selector)}`);
      for (const name of s.reads) {
        const css = applySplice("", setDeclaration("", s.selector, "both", name, "red"));
        const r = partRows(view(css, { target: "app" }), s).find((x) => x.name === name);
        assert.deepEqual([r?.value, r?.origin], ["red", "here"], `${printSelector(s.selector)} ${name}`);
        const back = applySplice(css, removeDeclaration(css, s.selector, "both", name)!);
        assert.ok(!partRows(view(back, { target: "app" }), s).some((x) => x.own), `${printSelector(s.selector)} ${name}`);
      }
    }
  }
});

test("a class can be in the states any widget can, and those the sheet gives it", () => {
  const states = (css: string) => sections(rules(css), "app").at(-1)!.parts[0]!.states;
  assert.deepEqual(states(".card { color: red }"), ["hover", "active", "focus", "disabled"]);
  assert.deepEqual(states(".card { color: red } .card:checked { color: blue }"), ["hover", "active", "focus", "disabled", "checked"]);
});

test("a filter finds sections, parts, properties and variables", () => {
  const find = (id: string, text: string) => filtered(SECTIONS.find((s) => s.id === id)!, ["--accent", "--radius"], text);
  assert.equal(find("slider", "Slid")!.parts.size, 3);
  assert.deepEqual([...find("slider", "thumb")!.parts], [[".slider-thumb", "all"]]);
  assert.deepEqual([...find("slider", "accent")!.parts], [["slider.", "matching"]]);
  assert.equal(find("slider", "caret"), null);
  assert.equal(find("theme", "radius")!.variables, "matching");
  assert.equal(find("theme", "")!.variables, "all");
});

test("a value that would end its declaration is refused", () => {
  for (const good of ["red", "calc(1px + 2px)", 'url("a;b")', "0 1px 2px #0003, 0 2px 3px red"]) assert.ok(fits(good), good);
  for (const bad of ["", "red;", "red; gap: 1px", "}", "a { b", "/* x", '"x', "a }"]) assert.ok(!fits(bad), bad);
});

test("every catalog selector reads back as written", () => {
  for (const p of PARTS) assert.deepEqual(parseSelector(printSelector(p.selector)), p.selector);
});

test("a row is as it was when only its place in the text changed, or another's value", () => {
  const css = "button { gap: 4px; color: var(--mine); }\n:root { --mine: #111; }\n";
  const [gap, color] = ["gap", "color"].map((name) => row(view(css), "button", name)!);
  const moved = view(`/* Above. */ ${css.replace("#111", "#222")}`);
  assert.ok(alike(gap!, row(moved, "button", "gap")!));
  // A variable it uses is a change to it.
  assert.ok(!alike(color!, row(moved, "button", "color")!));
  assert.ok(!alike(gap!, row(view(css.replace("4px", "5px")), "button", "gap")!));
  assert.ok(!alike(gap!, row(view(css.replace("gap: 4px;", "")), "button", "gap")!));
  assert.ok(!alike(gap!, row(view(css.replace("button", "button, label")), "button", "gap")!));
});

test("a value from the sheet an app came with is marked and explained as that", () => {
  const app = ":root { --accent: teal } button { color: teal }";
  const v = (sheet: string): View => ({
    cascade: cascade({ builtin: SYSTEM, app, sheet, target: "app" }), rules: rules(sheet), scope: "both", theme: "light",
  });
  const color = row(v(""), "button", "color")!;
  assert.deepEqual([color.value, color.origin, color.own], ["teal", "app", null]);
  assert.equal(explainProperty(color, "both", (s) => s.from), "From button in app.");
  assert.equal(row(v(""), "button", "border-width")!.origin, "builtin");
  assert.equal(row(v("button { color: red }"), "button", "color")!.origin, "here");
  const accent = variable(v(""), "--accent");
  assert.equal(accent.origin, "app");
  assert.equal(explainVariable(accent, "both", v("").cascade.variableSource("--accent", "light")), "From the sheet the app came with.");
});
