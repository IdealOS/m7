import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import {
  applies,
  parseSelector,
  printSelector,
  removeDeclaration,
  type Rule,
  rules,
  type Scope,
  type Selector,
  setDeclaration,
  splitOff,
} from "../src/rules.ts";
import { applySplice } from "../src/sheet.ts";

const SYSTEM = readFileSync(new URL("../../../crates/compositor/src/system.css", import.meta.url), "utf8");

const sel = (text: string): Selector => {
  const s = parseSelector(text);
  assert.ok(s, text);
  return s;
};
const set = (css: string, s: string, scope: Scope, prop: string, value: string) =>
  applySplice(css, setDeclaration(css, sel(s), scope, prop, value));
const remove = (css: string, s: string, scope: Scope, prop: string) => {
  const edit = removeDeclaration(css, sel(s), scope, prop);
  return edit && applySplice(css, edit);
};
const split = (css: string, s: string, scope: Scope, prop: string, value: string) => {
  const edit = splitOff(css, sel(s), scope, prop, value);
  return edit && applySplice(css, edit);
};
const outline = (rs: Rule[]) =>
  rs.map((r) => [r.scope, r.selectors.map((s) => s.text), r.decls.map((d) => [d.name, d.value])]);

test("selectors are a kind, a class or both, with a state, or :root", () => {
  assert.deepEqual(sel("button.primary:hover"), { root: false, kind: "button", class: "primary", state: "hover" });
  assert.deepEqual(sel(".list-row"), { root: false, kind: null, class: "list-row", state: null });
  assert.equal(sel(":root").root, true);
  // :pressed and :active are one state, written as on the web.
  assert.equal(printSelector(sel("text_field:pressed")), "text_field:active");
  for (const s of [":root", "button", ".a", "button.a:focus", ".a:odd"]) assert.equal(printSelector(sel(s)), s);
  for (const s of ["", "a b", "a > b", ".a.b", ":hover", "button:nope", "*", "a:hover:focus", "button :hover"]) {
    assert.equal(parseSelector(s), null, s);
  }
});

test("every rule of the built-in sheet is read, and nothing is left over", () => {
  const all = rules(SYSTEM);
  const chars = Array.from(SYSTEM);
  // As many as there are `{`s outside comments, less @dark's.
  assert.equal(all.length, SYSTEM.replace(/\/\*[^]*?\*\//g, "").split("{").length - 2);
  assert.ok(all.every((r) => r.closed && applies(r)));
  assert.deepEqual(new Set(all.map((r) => r.scope)), new Set(["both", "dark"]));
  for (const r of all) {
    assert.deepEqual([chars[r.open], chars[r.close]], ["{", "}"]);
    for (const s of r.selectors) {
      assert.equal(chars.slice(s.start, s.end).join(""), s.text);
      chars.fill(" ", s.start, s.end);
    }
    for (const d of r.decls) {
      assert.equal(chars.slice(d.valueStart, d.valueEnd).join(""), d.value);
      assert.ok(chars.slice(d.start, d.end).join("").startsWith(`${d.name}:`));
      assert.equal(chars[d.end - 1], ";");
      chars.fill(" ", d.start, d.end);
    }
    chars[r.open] = chars[r.close] = " ";
  }
  // With those blanked, only comments, commas and the theme block are left.
  const rest = chars.join("").replace(/\/\*[^]*?\*\//g, "").replace(/[\s,]+/g, "");
  assert.equal(rest, "@dark{}");
});

test("setting each of the built-in sheet's declarations to what it is changes nothing", () => {
  for (const r of rules(SYSTEM)) {
    for (const { selector } of r.selectors) {
      for (const d of r.decls) {
        const s = setDeclaration(SYSTEM, selector!, r.scope, d.name, d.value);
        assert.deepEqual([s.at, s.del, s.insert], [d.valueStart, d.valueEnd - d.valueStart, d.value]);
      }
    }
  }
});

test("rules have their theme, however its block is written", () => {
  const css = `button { color: red }
@dark { button { color: blue; } .a, .b:hover { gap: 2px } }
@media (prefers-color-scheme: light) { button { color: green } }
@LIGHT { label { color: #111 } }`;
  assert.deepEqual(outline(rules(css)), [
    ["both", ["button"], [["color", "red"]]],
    ["dark", ["button"], [["color", "blue"]]],
    ["dark", [".a", ".b:hover"], [["gap", "2px"]]],
    ["light", ["button"], [["color", "green"]]],
    ["light", ["label"], [["color", "#111"]]],
  ]);
});

test("comments and strings don't end a value, a selector or a rule", () => {
  const css = `/* button { color: red } */
text_field /* not { this */, text_area {
  /* color: red; */
  font-family: "a;b}", 'it\\'s {', serif; /* 🎨 */
  color /* the : text */ : /* was red; */ blue;
}`;
  const [r, ...more] = rules(css);
  assert.equal(more.length, 0);
  assert.deepEqual(outline([r!]), [
    ["both", ["text_field", "text_area"], [
      ["font-family", `"a;b}", 'it\\'s {', serif`],
      ["color", "/* was red; */ blue"],
    ]],
  ]);
  // Positions are characters: the emoji before this one counts once.
  const d = r!.decls[1]!;
  assert.equal(Array.from(css).slice(d.valueStart, d.valueEnd).join(""), d.value);
  assert.ok(set(css, "text_area", "both", "color", "green").includes("color /* the : text */ : green;\n}"));
});

test("rules the compositor leaves out are read but don't apply", () => {
  const applied = (css: string) => rules(css).map(applies);
  assert.deepEqual(applied("a b { color: red } button { color: red }"), [false, true]);
  assert.deepEqual(applied("button, .x.y { color: red }"), [false]);
  assert.deepEqual(applied(":root, button { color: red } :root { color: red }"), [false, true]);
  assert.deepEqual(applied("@media print { button { color: red } } @dark { button { } }"), [false, true]);
  // A rule left open swallows the next.
  assert.deepEqual(applied("button { color: red;\nlabel { color: blue; }"), [true, false]);
  // None of them is edited.
  assert.equal(
    set("@media print { button { color: red } }", "button", "both", "color", "blue"),
    "@media print { button { color: red } }\n\nbutton {\n  color: blue;\n}\n",
  );
});

test("a property named like an object's own is only a name", () => {
  assert.equal(set("a { constructor: x; toString: y }", "a", "both", "gap", "1px"), "a { constructor: x; toString: y; gap: 1px; }");
});

test("setting a declaration changes the one in force", () => {
  const css = "button { color: red; color: blue }\nbutton:hover { color: pink; }\n@dark { button { color: grey; } }\n";
  assert.equal(set(css, "button", "both", "color", "green"), css.replace("blue", "green"));
  assert.equal(set(css, "button:hover", "both", "color", "green"), css.replace("pink", "green"));
  assert.equal(set(css, "button", "dark", "color", "green"), css.replace("grey", "green"));
  // :pressed is the same selector as :active.
  assert.equal(set("a:pressed { color: red }", "a:active", "both", "color", "blue"), "a:pressed { color: blue }");
  assert.equal(
    set(".a { -webkit-background-clip: text; }", ".a", "both", "background-clip", "border-box"),
    ".a { -webkit-background-clip: border-box; }",
  );
});

test("a declaration a later shorthand resets isn't in force, so the new one follows it", () => {
  assert.equal(
    set(".a { background-color: red; background: blue; }", ".a", "both", "background-color", "green"),
    ".a { background-color: red; background: blue; background-color: green; }",
  );
  // Not back in the selector's own, earlier rule.
  assert.equal(
    set(".a { color: red; }\n.a, .b { padding: 4px; }\n", ".a", "both", "padding-left", "2px"),
    ".a { color: red; }\n.a, .b { padding: 4px; padding-left: 2px; }\n",
  );
  assert.equal(
    set(".a { outline-color: red; outline: 2px solid; }", ".a", "both", "outline-color", "green"),
    ".a { outline-color: green; outline: 2px solid; }",
    "an outline without a colour leaves it",
  );
  assert.equal(
    set(".a { outline-color: red; outline: 2px solid blue; }", ".a", "both", "outline-color", "green"),
    ".a { outline-color: red; outline: 2px solid blue; outline-color: green; }",
  );
});

test("a new declaration joins the selector's rule, as its others are written", () => {
  assert.equal(
    set("button {\n    color: red\n}\n", "button", "both", "gap", "4px"),
    "button {\n    color: red;\n    gap: 4px;\n}\n",
  );
  assert.equal(
    set("button { color: red; }\nbutton, menu { gap: 1px; }\n", "button", "both", "height", "9px"),
    "button { color: red; height: 9px; }\nbutton, menu { gap: 1px; }\n",
    "its own rule before one it shares",
  );
  assert.equal(
    set("button, menu { gap: 1px; }", "menu", "both", "height", "9px"),
    "button, menu { gap: 1px; height: 9px; }",
    "a shared rule in place",
  );
});

test("without a rule for the selector and theme, one is added at the end", () => {
  assert.equal(set("", "button:active", "both", "color", "red"), "button:active {\n  color: red;\n}\n");
  assert.equal(
    set("button { gap: 1px }", "button", "dark", "color", "red"),
    "button { gap: 1px }\n\n@dark {\n  button {\n    color: red;\n  }\n}\n",
  );
  // In the theme's block if the sheet ends with it, so edits don't pile up blocks.
  const once = set("", "button", "dark", "color", "red");
  assert.equal(
    set(once, "label", "dark", "color", "blue"),
    "@dark {\n  button {\n    color: red;\n  }\n  label {\n    color: blue;\n  }\n}\n",
  );
  assert.equal(
    set("@dark { a { gap: 1px } }", "b", "dark", "gap", "2px"),
    "@dark { a { gap: 1px }\n  b {\n    gap: 2px;\n  }\n}",
  );
  // Not in one that other rules follow, which would come after it.
  assert.ok(set(`${once}.x { color: red }\n`, "label", "dark", "color", "blue").endsWith("}\n\n@dark {\n  label {\n    color: blue;\n  }\n}\n"));
  assert.ok(set(once, "label", "light", "color", "blue").endsWith("}\n\n@light {\n  label {\n    color: blue;\n  }\n}\n"));
});

test("removing a declaration takes the one in force, with its line", () => {
  assert.equal(remove("button {\n  color: red;\n  gap: 1px;\n}\n", "button", "both", "color"), "button {\n  gap: 1px;\n}\n");
  assert.equal(remove("button, menu { color: red; gap: 1px }", "menu", "both", "color"), "button, menu { gap: 1px }");
  assert.equal(remove("button { color: red }", "button", "dark", "color"), null);
  assert.equal(remove("button { color: red }", "button:hover", "both", "color"), null);
  assert.equal(remove("a { background-color: red; background: blue }", "a", "both", "background-color"), null);
});

test("splitting a selector off a shared rule gives it one of its own right after", () => {
  assert.equal(
    split("text_field, text_area { color: red; }\nlabel { gap: 1px }\n", "text_area", "both", "color", "blue"),
    "text_field, text_area { color: red; }\ntext_area {\n  color: blue;\n}\nlabel { gap: 1px }\n",
  );
  const dark = "@dark {\n  a,\n  b {\n    color: red;\n  }\n}\n";
  const out = split(dark, "b", "dark", "color", "blue")!;
  assert.equal(out, "@dark {\n  a,\n  b {\n    color: red;\n  }\n  b {\n    color: blue;\n  }\n}\n");
  // From then on it's the one edited.
  assert.equal(set(out, "b", "dark", "color", "green"), out.replace("blue", "green"));
  assert.equal(split(out, "b", "dark", "color", "green"), null);
  assert.equal(split("a { color: red }", "a", "both", "color", "blue"), null);
  assert.equal(split("a, b { color: red }", "c", "both", "color", "blue"), null);
});

test("a declaration set in any built-in rule can be set, read back and removed", () => {
  for (const s of ["button", "text_area:focus", ".primary:active", "graph", ".new-one"]) {
    for (const scope of ["both", "light", "dark"] as const) {
      const out = set(SYSTEM, s, scope, "outline-offset", "3px");
      const found = rules(out).filter((r) => r.decls.some((d) => d.name === "outline-offset" && d.value === "3px"));
      assert.equal(found.length, 1);
      assert.equal(found[0]!.scope, scope);
      assert.ok(applies(found[0]!) && found[0]!.selectors.some((w) => printSelector(w.selector!) === s));
      assert.ok(!remove(out, s, scope, "outline-offset")!.includes("outline-offset: 3px"));
    }
  }
});

test("taking out a rule's last declaration takes the rule, and leaves the text as it was before it", () => {
  for (const [css, scope] of [["/* Mine. */\n", "both"], ["", "both"], ["label { gap: 2px; }\n", "dark"]] as const) {
    assert.equal(remove(set(css, "button", scope, "gap", "4px"), "button", scope, "gap"), css);
  }
  // In the middle, and on one line.
  assert.equal(remove("a { gap: 1px; }\n\nb {\n  gap: 2px;\n}\n\nc { gap: 3px; }\n", "b", "both", "gap"), "a { gap: 1px; }\n\nc { gap: 3px; }\n");
  assert.equal(remove("a { gap: 1px } b { gap: 2px } c { gap: 3px }", "b", "both", "gap"), "a { gap: 1px }  c { gap: 3px }");
  // A theme block goes with the last of its rules only.
  assert.equal(remove("@dark {\n  a { gap: 1px; }\n  b { gap: 2px; }\n}\n", "b", "dark", "gap"), "@dark {\n  a { gap: 1px; }\n}\n");
  // What else is in it stays: another declaration, or a comment.
  assert.equal(remove("a { gap: 1px; color: red; }", "a", "both", "gap"), "a { color: red; }");
  assert.equal(remove("a { /* wide */ gap: 1px; }", "a", "both", "gap"), "a { /* wide */ }");
  assert.equal(remove("/* A. */ @dark { a { gap: 1px; } }", "a", "dark", "gap"), "/* A. */ ");
  // One that was empty before is nobody's business here.
  assert.equal(remove("b { }\na { gap: 1px; }\n", "a", "both", "gap"), "b { }\n");
});
