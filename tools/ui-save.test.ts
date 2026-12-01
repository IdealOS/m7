import assert from "node:assert/strict";
import { test } from "node:test";

import { editsFrom, literal, lookup, patchCall, type TreeNode } from "./ui-save.ts";

/** Patch the call at the first `needle` in `src` (line and column found from it). */
function patch(src: string, needle: string, prop: string, value: unknown, nth = 0) {
  let at = -1;
  for (let i = 0; i <= nth; i++) at = src.indexOf(needle, at + 1);
  assert.ok(at >= 0, `no ${needle}`);
  const before = src.slice(0, at);
  const line = before.split("\n").length;
  const col = at - before.lastIndexOf("\n");
  return patchCall(src, line, col, prop, value);
}

const text = (r: ReturnType<typeof patchCall>) => {
  assert.ok("text" in r, "error" in r ? r.error : "");
  return r.text;
};

test("a source map leads a bundle's line and column back to the source", () => {
  // Line 1: col 0 ← a.ts 1:0, col 6 ← a.ts 1:6. Line 2: col 2 ← b.ts 3:10
  // (source columns carry on from the line before; generated ones start again).
  const map = { sources: ["a.ts", "b.ts"], mappings: "AAAA,MAAM;ECEI" };
  assert.deepEqual(lookup(map, 1, 1), { source: "a.ts", line: 1, col: 1 });
  assert.deepEqual(lookup(map, 1, 9), { source: "a.ts", line: 1, col: 7 }, "the segment at or before");
  assert.deepEqual(lookup(map, 2, 3), { source: "b.ts", line: 3, col: 11 });
  assert.equal(lookup(map, 2, 1), undefined, "nothing before the first segment");
  assert.equal(lookup(map, 9, 1), undefined);
});

test("a written-out prop is replaced; the rest of the call stays as it was", () => {
  const src = `label({ text: "Count", size: 22, weight: "bold" }),\nbutton({ label: 'Add one', onClick: () => go({ n: 1 }) }),`;
  assert.equal(
    text(patch(src, "label(", "text", "Total")),
    `label({ text: "Total", size: 22, weight: "bold" }),\nbutton({ label: 'Add one', onClick: () => go({ n: 1 }) }),`,
  );
  assert.equal(text(patch(src, "label(", "size", 30)), src.replace("size: 22", "size: 30"));
  assert.equal(text(patch(src, "button(", "label", 'Say "hi"')), src.replace("'Add one'", '"Say \\"hi\\""'));
  // Two calls on one line: the column says which.
  const two = `hstack({}, label({ text: "a" }), label({ text: "b" }))`;
  assert.equal(text(patch(two, "label(", "text", "B", 1)), two.replace('"b"', '"B"'));
});

test("a prop the call didn't have is added, on one line or as a line of its own", () => {
  assert.equal(text(patch(`button({ label: "Go" })`, "button(", "icon", "play")), `button({ label: "Go", icon: "play" })`);
  assert.equal(text(patch(`vstack({}, x)`, "vstack(", "padding", [4, 8])), `vstack({ padding: [4, 8] }, x)`);
  assert.equal(
    text(patch(`button({\n  label: "Go",\n  onClick,\n})`, "button(", "icon", "play")),
    `button({\n  label: "Go",\n  onClick,\n  icon: "play",\n})`,
  );
  assert.equal(
    text(patch(`button({\n    label: "Go"\n  })`, "button(", "icon", "play")),
    `button({\n    label: "Go",\n    icon: "play"\n  })`,
  );
});

test("a prop set to nothing is taken out with its comma", () => {
  const p = (src: string, prop: string) => text(patch(src, "b(", prop, null));
  assert.equal(p(`b({ label: "Go", icon: "play", size: 2 })`, "icon"), `b({ label: "Go", size: 2 })`);
  assert.equal(p(`b({ label: "Go", icon: "play" })`, "icon"), `b({ label: "Go" })`);
  assert.equal(p(`b({ label: "Go", icon: "play", })`, "icon"), `b({ label: "Go", })`);
  assert.equal(p(`b({ icon: "play" })`, "icon"), `b({})`);
  assert.equal(p(`b({\n  icon: "play",\n  label: "Go",\n})`, "icon"), `b({\n  label: "Go",\n})`);
  assert.ok("error" in patch(`b({ label: "Go" })`, "b(", "icon", null));
});

test("what isn't written out there is left alone, saying why and where", () => {
  const src = [
    "export const view = () =>",
    "  vstack(",
    "    {},",
    "    label({ text: () => `Count: ${count()}`, size: 22 }),",
    "    label({ text: title, size }),",
    "    label(props),",
    "    label({ text: big ? \"Big\" : \"Small\" }),",
    "  );",
  ].join("\n");
  const err = (r: ReturnType<typeof patchCall>) => {
    assert.ok("error" in r, "should be refused");
    return [r.error, r.line];
  };
  const [fn, fnLine] = err(patch(src, "label(", "text", "x"));
  assert.match(String(fn), /computed by a function/);
  assert.equal(fnLine, 4);
  assert.match(String(err(patch(src, "label(", "text", "x", 1))[0]), /expression: title/);
  assert.match(String(err(patch(src, "label(", "size", 9, 1))[0]), /variable of that name/);
  assert.match(String(err(patch(src, "label(", "text", "x", 2))[0]), /aren't written out/);
  assert.match(String(err(patch(src, "label(", "text", "x", 3))[0]), /expression/);
  // A literal next to a computed one can still change.
  assert.match(text(patch(src, "label(", "size", 30)), /size: 30 }\),/);
  assert.match(String(err(patchCall(src, 1, 1, "text", "x"))[0]), /isn't a call|no call/);
});

test("strings, templates and comments with brackets and commas in them don't confuse it", () => {
  const src = 'label({ text: "a, b: {c}", /* x: 1, } */ size: 2, color: `$accent`, style: { w: [1, 2] } })';
  assert.equal(text(patch(src, "label(", "size", 3)), src.replace("size: 2", "size: 3"));
  assert.equal(text(patch(src, "label(", "color", "$muted")), src.replace("`$accent`", '"$muted"'));
  assert.equal(text(patch(src, "label(", "text", "z")), src.replace('"a, b: {c}"', '"z"'));
});

const node = (over: Partial<TreeNode> & Pick<TreeNode, "id">): TreeNode => ({ type: "label", props: {}, ...over });

test("edits come from the tree's changed props, at the call that made each node", () => {
  const tree = node({
    id: 1,
    type: "group",
    children: [
      node({ id: 2, props: { text: "Hi", debug_src: "9:5" }, overridden: { text: "Count: 0" } }),
      node({ id: 3, type: "button", props: { label: "Play", debug_src: "10:5" }, overridden: { label: "Go", icon: null } }),
      // A list's rows: one call, changed alike (one edit) or differently (a conflict).
      node({ id: 4, props: { text: "Row", debug_src: "20:7" }, overridden: { text: "r" } }),
      node({ id: 5, props: { text: "Row", debug_src: "20:7" }, overridden: { text: "r" } }),
      node({ id: 6, props: { text: "Other", debug_src: "20:7" }, overridden: { text: "r" } }),
      node({ id: 7, props: { text: "x".repeat(200) + "…", debug_src: "30:1" }, overridden: { text: "y" } }),
      node({ id: 8, props: { text: "No place" }, overridden: { text: "z" } }),
    ],
  });
  const { edits, problems } = editsFrom(tree);
  assert.deepEqual(
    edits.map((e) => [e.src, e.prop, e.value, e.node]),
    [
      ["9:5", "text", "Hi", "label #2"],
      ["10:5", "label", "Play", "button #3"],
      ["10:5", "icon", null, "button #3"],
      ["20:7", "text", "Row", "label #4"],
    ],
  );
  assert.equal(problems.length, 3);
  assert.match(problems[0], /label #6 text: made by the same call as label #4/);
  assert.match(problems[1], /label #7 text: over 200 characters/);
  assert.match(problems[2], /label #8 text: .*SDK/);
  assert.equal(literal([4, 8]), "[4, 8]");
});
