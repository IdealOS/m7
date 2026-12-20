import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";

import { blurRadius, CATEGORIES, formatValue, isEdited, isHeavy, isHex, matches, typedNumber, normalHex, notes, parseMeta, shaderParams, splitUnit, usesProgress, usesTime } from "../src/effects.ts";

const DIR = join(import.meta.dirname, "..", "..", "..", "crates", "compositor", "src", "effects");
const library = readdirSync(DIR)
  .filter((f) => f.endsWith(".wgsl"))
  .map((f) => ({ file: f, source: readFileSync(join(DIR, f), "utf8") }));

test("every library effect has a name, a known category, a tier and an effect function", () => {
  assert.equal(library.length, 26);
  for (const { file, source } of library) {
    const m = parseMeta(source);
    assert.notEqual(m.name, "Untitled", file);
    assert.ok(CATEGORIES.includes(m.category), `${file}: ${m.category}`);
    assert.ok(m.tier, file);
    assert.match(source, /fn effect\(uv: vec2f\) -> vec4f/, file);
  }
});

test("params are read as Shader Lab reads them", () => {
  const m = parseMeta(
    [
      '// @param blur f32 0 80 0.5 36 "Blur (px)"',
      '// @param inset bool 1 "Inset"',
      '// @param color color #f00 0.5 "Color"',
      '// @param blur f32 0 1 0.1 0 "Again"',
      '// @param 2bad f32 0 1 0.1 0 "Bad"',
    ].join("\n"),
  );
  assert.deepEqual(
    m.params.map((p) => [p.key, p.type, p.def, p.label]),
    [
      ["blur", "f32", 36, "Blur (px)"],
      ["inset", "bool", true, "Inset"],
      ["color", "color", "#ff0000", "Color"],
    ],
  );
  assert.equal(m.params[2].alpha, 0.5);
  assert.equal(m.params[0].step, 0.5);
});

test("the shader node gets each param's value, or its default, colours with their alpha", () => {
  const { params } = parseMeta('// @param a f32 0 1 0.1 0.5 "A"\n// @param c color #ffffff 0.25 "C"\n// @param b bool 0 "B"');
  assert.deepEqual(shaderParams(params, {}), { a: 0.5, c: [1, 1, 1, 0.25], b: false });
  assert.deepEqual(shaderParams(params, { a: 0.9, c: "#000000", b: true }), { a: 0.9, c: [0, 0, 0, 0.25], b: true });
});

test("colours, numbers and notes", () => {
  assert.equal(normalHex("#ABC"), "#aabbcc");
  assert.equal(normalHex("nope"), "#ffffff");
  assert.ok(isHex("#123456") && !isHex("123456"));
  assert.equal(formatValue(0.123456, 0.01), "0.12");
  assert.equal(formatValue(36, 1), "36");
  assert.ok(usesTime("fn effect() { seconds(); }"));
  assert.ok(!usesTime("// seconds()\nfn effect() {}"), "a comment doesn't count");
  const blur = library.find((e) => e.file === "blur.wgsl")!.source;
  assert.match(notes(blur).map((n) => n.text).join(" "), /ahead of time/);
  const worked = blur.replace("P.radius)", "P.radius * 2.0)");
  assert.match(notes(worked).map((n) => n.text).join(" "), /64 texture reads/);
  const lens = library.find((e) => e.file === "lens.wgsl")!.source;
  assert.match(notes(lens).map((n) => n.text).join(" "), /pointer/);
  const wobbly = library.find((e) => e.file === "wobbly.wgsl")!.source;
  assert.match(notes(wobbly).map((n) => n.text).join(" "), /springs/);
});

test("costs are told apart from the rest, and which effects play open and closed", () => {
  const blur = library.find((e) => e.file === "blur.wgsl")!.source;
  assert.ok(!isHeavy(blur), "a blur by one param is made ahead");
  assert.equal(notes(blur.replace("P.radius)", "P.radius * 2.0)"))[0].kind, "cost");
  for (const file of ["bloom.wgsl", "frosted.wgsl", "liquid_glass.wgsl"]) {
    assert.ok(!isHeavy(library.find((e) => e.file === file)!.source), file);
  }
  const numbers = ["r", "s"];
  assert.equal(blurRadius("return blurSrc(uv, P.r) + blurSrc(f(uv), P.r);", "blurSrc", numbers), "r");
  assert.equal(blurRadius("return blurSrc(uv, P.r) + blurSrc(uv, P.s);", "blurSrc", numbers), null);
  assert.equal(blurRadius("return blurSrc(uv, P.on);", "blurSrc", numbers), null);
  assert.equal(blurRadius("return myblurSrc(uv, 3.0);", "blurSrc", numbers), "");
  const lens = library.find((e) => e.file === "lens.wgsl")!.source;
  assert.ok(notes(lens).every((n) => n.kind === "info"));
  const transitions = library.filter((e) => usesProgress(e.source)).map((e) => e.file).sort();
  assert.deepEqual(transitions, ["dissolve.wgsl", "zoom.wgsl"]);
  assert.ok(!usesProgress("// progress()\nfn effect() {}"), "a comment doesn't count");
});

test("a label's unit", () => {
  assert.deepEqual(splitUnit("Backdrop blur (px)"), { name: "Backdrop blur", unit: "px" });
  assert.deepEqual(splitUnit("Tint amount"), { name: "Tint amount", unit: "" });
});

test("heavy effects, edited params, typed numbers and the filter", () => {
  const src = (f: string) => library.find((e) => e.file === f)!.source;
  assert.ok(!isHeavy(src("frosted.wgsl")), "its blur is made ahead (#370)");
  assert.ok(isHeavy(src("frosted.wgsl").replace("P.blur)", "P.blur * 2.0)")));
  assert.ok(!isHeavy(src("opacity.wgsl")));
  const { params } = parseMeta('// @param a f32 0 10 0.5 2 "A (px)"\n// @param b bool 0 "B"');
  assert.ok(!isEdited(params, {}));
  assert.ok(!isEdited(params, { a: 2, b: false }), "a default isn't an edit");
  assert.ok(isEdited(params, { a: 3 }));
  assert.equal(typedNumber(" 4.5 ", params[0]), 4.5);
  assert.equal(typedNumber("99", params[0]), 10);
  assert.equal(typedNumber("-1", params[0]), 0);
  assert.equal(typedNumber("abc", params[0]), null);
  assert.equal(typedNumber("", params[0]), null);
  const glass = parseMeta(src("frosted.wgsl"));
  assert.ok(matches(glass, "") && matches(glass, "FROST") && matches(glass, "glass"));
  assert.ok(!matches(glass, "ripple"));
});
