import assert from "node:assert/strict";
import { test } from "node:test";
import { importedText, savedText } from "../src/imported.ts";

test("what a Word file had that isn't here is said in words", () => {
  assert.equal(importedText({ leftOut: { footnote: 1, chart: 1200, hidden: 9, raised: 2, somethingNew: 1 }, fonts: { Aptos: "Liberation Sans" } }), "Left out of this copy: 1,200 charts, 1 footnote and hidden text. Superscripts and subscripts are ordinary text. Aptos is shown as Liberation Sans.");
  const fonts = Object.fromEntries(["A", "B", "C", "D", "E"].map((f) => [f, "Gelasio"]));
  assert.equal(importedText({ fonts }), "A is shown as Gelasio, B is shown as Gelasio and C is shown as Gelasio, and 2 other fonts changed too.");
});

test("nothing is said when there's nothing to say, or it's nonsense", () => {
  for (const v of [undefined, null, {}, [], "x", { leftOut: 3, fonts: ["a"] }, { leftOut: { footnote: "many", comment: -1 }, fonts: { a: 2 } }]) assert.equal(importedText(v), "");
});

test("saving as Word says what isn't in the file", () => {
  assert.equal(savedText("Trip", {}), "“Trip” is a Word file in the database now.");
  assert.equal(savedText("Trip", { picture: 1, placed: 2 }), "“Trip” is a Word file in the database now, without 1 picture and 2 things placed on the page.");
});
