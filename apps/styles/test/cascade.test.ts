import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { cascade, resolveAll, type Sheets, specificity } from "../src/cascade.ts";
import { parseSelector, rules } from "../src/rules.ts";

const SYSTEM = readFileSync(new URL("../../../crates/compositor/src/system.css", import.meta.url), "utf8");

/** Each property of `selector`, with its value and where it's from. */
function look(sheets: Partial<Sheets>, selector: string, theme: "light" | "dark" = "light") {
  const c = cascade({ builtin: "", sheet: "", target: "app", ...sheets });
  return Object.fromEntries([...c.computed(parseSelector(selector)!, theme)].map(([k, v]) => [k, [v.value, v.origin]]));
}

test("a kind counts 1, a class and a state 10 each", () => {
  const of = (s: string) => specificity(parseSelector(s)!);
  assert.deepEqual([":root", "button", ".a", "button.a", "button:hover", "button.a:hover"].map(of), [0, 1, 10, 11, 11, 21]);
});

test("within a sheet the more specific rule wins, then the later one", () => {
  const sheet = `.big { color: class }
label { color: first; gap: kind } label { color: second }
label.big:hover { gap: both }
label:hover { gap: state }`;
  assert.deepEqual(look({ sheet }, "label"), { gap: ["kind", "sheet"], color: ["second", "sheet"] });
  assert.equal(look({ sheet }, "label.big").color![0], "class");
  assert.equal(look({ sheet }, "label.big:hover").gap![0], "both");
  // A class alone isn't known to be a label, so a label's rules aren't its.
  assert.deepEqual(look({ sheet }, ".big"), { color: ["class", "sheet"] });
});

test("a shared rule counts as the most specific of its selectors that match", () => {
  const sheet = "button, .a { color: shared } button { color: kind }";
  assert.equal(look({ sheet }, "button").color![0], "kind");
  assert.equal(look({ sheet }, "button.a").color![0], "shared");
});

test("an app's sheet beats the built-in one, however specific", () => {
  const sheets = { builtin: "button:pressed { background: #333; gap: 1px }", sheet: "button { background: #ccc }" };
  assert.deepEqual(look(sheets, "button:active"), {
    gap: ["1px", "builtin"],
    background: ["#ccc", "normal-state"],
  });
});

test("edits to the system's sheet are as if at its end, so specificity still counts", () => {
  const sheets = {
    target: "system",
    builtin: "button { background: #eee } button:pressed { background: #333 }",
    sheet: "button { background: #ccc }",
  } as const;
  assert.deepEqual(look(sheets, "button"), { background: ["#ccc", "sheet"] });
  assert.deepEqual(look(sheets, "button:active"), { background: ["#333", "builtin"] });
});

test("a state's selector says what it has from the normal state", () => {
  const sheets = { builtin: "button { color: a; gap: b } button:hover { color: c }", sheet: "button:hover { height: d }" };
  assert.deepEqual(look(sheets, "button:hover"), {
    gap: ["b", "normal-state"],
    color: ["c", "builtin"],
    height: ["d", "sheet"],
  });
  assert.deepEqual(look(sheets, "button"), { color: ["a", "builtin"], gap: ["b", "builtin"] });
});

test("a theme's rules apply in it alone, in their place in the order", () => {
  const sheet = "@dark { button { color: dark } } button { gap: 1px } @light { button { color: light } }";
  assert.equal(look({ sheet }, "button", "dark").color![0], "dark");
  assert.equal(look({ sheet }, "button", "light").color![0], "light");
  // A theme block doesn't weigh more: a plain rule after it wins.
  assert.equal(look({ sheet: `${sheet} button { color: later }` }, "button", "dark").color![0], "later");
});

test("a shorthand resets what it covers, and a longhand after it stands beside it", () => {
  const keys = (sheet: string) => Object.keys(look({ sheet }, "a"));
  assert.deepEqual(keys("a { background-image: none; background: red }"), ["background"]);
  assert.deepEqual(keys("a { background: red; background-image: none }"), ["background", "background-image"]);
  assert.deepEqual(keys("a { border-top: 1px solid red; border-color: red; border: 1px solid blue }"), ["border"]);
  assert.deepEqual(keys("a { border-color: red; border-top: 1px solid }"), ["border-color", "border-top"]);
  assert.deepEqual(keys("a { border-color: red; border-top: 1px solid var(--x) }"), ["border-top"]);
  assert.deepEqual(keys("a { border-top-left-radius: 1px; border-radius: 2px }"), ["border-radius"]);
  // Across rules too: the later one moves to the end.
  assert.deepEqual(keys("a { padding-left: 1px; gap: 1px } a { padding: 2px } a { gap: 2px }"), ["padding", "gap"]);
});

test("rules the compositor leaves out count for nothing", () => {
  assert.deepEqual(look({ sheet: "button, x y { color: red } @media print { button { color: red } }" }, "button"), {});
});

test("variables are followed: inside a value, through others, and to a fallback", () => {
  const vars: Record<string, string> = { "--c": "var(--d)", "--d": "#123", "--pad": "calc(var(--p) * 2)", "--p": "3px" };
  const lookup = (n: string) => vars[n];
  assert.equal(resolveAll("0 8px var(--pad) var(--c)", lookup), "0 8px calc(3px * 2) #123");
  assert.equal(resolveAll("linear-gradient(var(--c), var(--no, rgb(1, 2, 3)) 4px)", lookup), "linear-gradient(#123, rgb(1, 2, 3) 4px)");
  assert.equal(resolveAll("1px var(--no)", lookup), "1px var(--no)");
  assert.equal(resolveAll("var(--loop) x", () => "var(--loop)"), "var(--loop) x");
  // One that holds itself many times over stops at once, rather than growing.
  const many = `calc(${Array(20).fill("var(--many)").join(" + ")})`;
  assert.equal(resolveAll("var(--many)", () => many), many);
  assert.equal(resolveAll("calc(var(--p", lookup), "calc(var(--p");
});

test("an app's variables beat the built-in ones; edits to the system's share its themes", () => {
  const sheets = {
    builtin: ":root { --a: light; } @dark { :root { --a: dark; } } button { color: var(--a) }",
    sheet: ":root { --a: mine; }",
  };
  assert.equal(look({ ...sheets, target: "app" }, "button", "dark").color![0], "mine");
  // As one sheet, its @dark block beats the plain :root, wherever each is.
  assert.equal(look({ ...sheets, target: "system" }, "button", "light").color![0], "mine");
  assert.equal(look({ ...sheets, target: "system" }, "button", "dark").color![0], "dark");
});

test("a length set for one theme holds only in it, above where it's set too", () => {
  // As the compositor has it (style.rs: a_length_set_for_one_theme_holds_only_in_it).
  const builtin = ":root { --h: 26px; --pad: calc(var(--h) / 2); } button { height: var(--h); padding-left: var(--pad); }";
  for (const block of ["@dark", "@media (prefers-color-scheme: dark)"]) {
    for (const target of ["system", "app"] as const) {
      const at = (theme: "light" | "dark") =>
        look({ builtin, sheet: `${block} { :root { --h: 40px; } }`, target }, "button", theme);
      assert.equal(at("light").height![0], "26px");
      assert.equal(at("dark").height![0], "40px");
      assert.equal(at("dark")["padding-left"]![0], "calc(40px / 2)");
    }
  }
});

test("the built-in sheet's own rules come out as it says", () => {
  const at = (s: string, theme: "light" | "dark" = "light") => look({ builtin: SYSTEM }, s, theme);
  assert.deepEqual(at("button:hover").background, ["#ececec", "builtin"]);
  assert.deepEqual(at("button:hover").height, ["26px", "normal-state"]);
  assert.deepEqual(at("button:hover", "dark").background, ["#444444", "builtin"]);
  assert.deepEqual(at("button.primary:active").background, ["#f08c00", "builtin"]);
  assert.deepEqual(at("button.primary").padding, ["3px 7px", "builtin"]);
  assert.deepEqual(at(".window:focus", "dark")["box-shadow"], ["0 8px 48px #00000080", "builtin"]);
  assert.deepEqual(at(":root")["accent-color"], ["#ffa733", "builtin"]);
  // Every variable it names is one it sets.
  for (const r of rules(SYSTEM)) {
    for (const { text } of r.selectors) {
      for (const [prop, [value]] of Object.entries(at(text, "dark"))) assert.ok(!value!.includes("var("), `${text} ${prop}`);
    }
  }
});

test("the edits to an app's sheet are as if at the end of the one it came with", () => {
  const sheets = {
    builtin: "button { background: #eee; gap: 1px } button:hover { background: #ddd }",
    app: "button { background: #333; color: app } button:hover { background: #444 }",
    sheet: "button { background: #ccc }",
  };
  assert.deepEqual(look(sheets, "button"), { gap: ["1px", "builtin"], color: ["app", "app"], background: ["#ccc", "sheet"] });
  // A more specific rule of the app's still wins.
  assert.deepEqual(look(sheets, "button:hover").background, ["#444", "app"]);
  assert.equal(look(sheets, "button:hover").color![1], "normal-state");
});

test("an app's variables come between the built-in ones and the edits", () => {
  const builtin = ":root { --a: 1; --b: 1; --c: 1 } @dark { :root { --a: 1d; --b: 1d } }";
  const app = ":root { --a: 2; --b: 2 } @dark { :root { --b: 2d } }";
  const c = cascade({ builtin, app, sheet: ":root { --b: 3 }", target: "app" });
  const at = (name: string, theme: "light" | "dark") => {
    const v = c.variableSource(name, theme)!;
    return [v.value, v.from];
  };
  assert.deepEqual([at("--a", "light"), at("--a", "dark")], [["2", "app"], ["2", "app"]]);
  assert.deepEqual([at("--b", "light"), at("--b", "dark")], [["3", "sheet"], ["2d", "app"]]);
  assert.deepEqual(at("--c", "light"), ["1", "builtin"]);
});
