import assert from "node:assert/strict";
import { test } from "node:test";

import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { chainOf, findCall } from "./source-calls.ts";
import { editsFrom, line, literal, lookup, patchCall, report, save, type Edit, type TreeNode } from "./ui-save.ts";

/** Patch the call at the first `needle` in `src` (line and column found from it). */
function patch(src: string, needle: string, prop: string, value: unknown, nth = 0, chain?: string[]) {
  let at = -1;
  for (let i = 0; i <= nth; i++) at = src.indexOf(needle, at + 1);
  assert.ok(at >= 0, `no ${needle}`);
  const before = src.slice(0, at);
  const line = before.split("\n").length;
  const col = at - before.lastIndexOf("\n");
  return patchCall(src, line, col, prop, value, chain);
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
  assert.deepEqual(
    problems.map((p) => p.what),
    ["label #6 text", "label #7 text", "label #8 text"],
  );
  assert.match(problems[0].error, /^made by the same call as label #4/);
  assert.match(problems[1].error, /^over 200 characters/);
  assert.match(problems[2].error, /SDK/);
  assert.equal(literal([4, 8]), "[4, 8]");
});

test("the report: saved, not saved at a place, and not tried, each as a line", () => {
  const edit = (node: string, value: unknown): Edit => ({ src: "3:9", prop: "text", value, node });
  const items = report(
    [
      { edit: edit("label #2", "Hi"), where: "src/main.ts:7" },
      { edit: edit("label #3", "Total"), where: "src/main.ts:8", error: "text is computed by a function" },
      { edit: edit("label #4", "X"), error: "the source map has nothing at 3:9" },
    ],
    [{ what: "label #8 text", error: "no SDK place" }],
  );
  assert.deepEqual(items, [
    { saved: true, what: 'label #2 text = "Hi"', where: "src/main.ts:7" },
    { saved: false, what: 'label #3 text = "Total"', where: "src/main.ts:8", error: "text is computed by a function" },
    { saved: false, what: 'label #4 text = "X"', where: "3:9", error: "the source map has nothing at 3:9" },
    { saved: false, what: "label #8 text", error: "no SDK place" },
  ]);
  assert.deepEqual(
    items.map((i) => line(i, false)),
    [
      'saved  src/main.ts:7  label #2 text = "Hi"',
      'not saved  src/main.ts:8  label #3 text = "Total": text is computed by a function',
      'not saved  3:9  label #4 text = "X": the source map has nothing at 3:9',
      "not saved  label #8 text: no SDK place",
    ],
  );
  assert.equal(line(items[0], true), 'would save  src/main.ts:7  label #2 text = "Hi"');
});

test("--json prints the report and exits 0, even with edits it couldn't save", () => {
  const dir = mkdtempSync(join(tmpdir(), "ui-save-"));
  try {
    mkdirSync(join(dir, "dist"));
    // An empty map: nothing in it leads anywhere.
    writeFileSync(join(dir, "dist", "app.js.map"), JSON.stringify({ version: 3, sources: [], mappings: "" }));
    const tree = node({
      id: 1,
      type: "group",
      children: [
        node({ id: 2, props: { text: "Hi", debug_src: "1:1" }, overridden: { text: "Count" } }),
        node({ id: 3, props: { text: "Yo" }, overridden: { text: "z" } }),
      ],
    });
    const run = (...args: string[]) =>
      execFileSync(process.execPath, [join(import.meta.dirname, "ui-save.ts"), dir, "--tree", "-", ...args], {
        input: JSON.stringify({ root: tree }),
        encoding: "utf8",
      });
    const out = JSON.parse(run("--json", "--dry-run")) as { dry_run: boolean; items: { saved: boolean; what: string }[] };
    assert.equal(out.dry_run, true);
    assert.deepEqual(
      out.items.map((i) => [i.saved, i.what]),
      [
        [false, 'label #2 text = "Hi"'],
        [false, "label #3 text"],
      ],
    );
    // Nothing changed in the window: an empty report.
    const none = execFileSync(process.execPath, [join(import.meta.dirname, "ui-save.ts"), dir, "--tree", "-", "--json"], {
      input: JSON.stringify({ root: node({ id: 1 }) }),
      encoding: "utf8",
    });
    assert.deepEqual(JSON.parse(none), { dry_run: false, items: [] });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

// QuickJS puts a call's frame at the last place it marked before calling, which
// for a stack is its last argument: an hstack and the button in it come with the
// same debug_src. Seen in Music, where `wrap: true` on an hstack was written
// into its button.
const music = [
  "const main = vstack(",
  "  { grow: 1 },",
  "  hstack(",
  '    { gap: 10, align: "center" },',
  '    label({ text: heading, size: 20 }),',
  '    button({ icon: "chevron-left", label: "Back", onClick: back }),',
  "  ),",
  ");",
].join("\n");

test("a stack sharing its last child's place is edited, not the child", () => {
  // The place both come with: `button(`.
  assert.equal(text(patch(music, "button(", "wrap", true, 0, ["button", "hstack"])), music.replace('align: "center" }', 'align: "center", wrap: true }'));
  // The button itself is still the button.
  assert.equal(text(patch(music, "button(", "label", "Go", 0, ["button"])), music.replace('"Back"', '"Go"'));
  // The vstack around both shares it too, and is the next call out.
  assert.equal(text(patch(music, "button(", "gap", 4, 0, ["button", "hstack", "vstack"])), music.replace("{ grow: 1 }", "{ grow: 1, gap: 4 }"));
});

test("the call is found by the node's kind, out through the calls around the place", () => {
  const at = (src: string, needle: string, chain: string[]) => src.slice(findCall(src, src.indexOf(needle), chain)).split("(")[0];
  // A stack inside a stack: each is past the one in it.
  const nested = `hstack({ a: 1 }, hstack({ b: 2 }, label({ text: ")" })))`;
  assert.equal(findCall(nested, nested.indexOf("label("), ["label", "hstack", "hstack"]), 0);
  assert.equal(findCall(nested, nested.indexOf("label("), ["label", "hstack"]), nested.indexOf("hstack", 1));
  // A last argument that isn't a call: QuickJS gives the place of the name.
  assert.equal(at(`ui.hstack({ gap: 1 },\n  control)`, "control", ["hstack"]), "ui.hstack");
  // Kinds named differently from their functions.
  assert.equal(at(`textField({ value: v })`, "textField", ["text_field"]), "textField");
  assert.equal(at(`table({ rows: 3 }, (i) => row(i))`, "table", ["vlist"]), "table");
  // A kind with nothing to match (the SDK's listStatus makes an hstack) leaves the call there.
  assert.equal(at(`vstack({}, listStatus({ loading }))`, "listStatus", ["hstack"]), "listStatus");
  assert.equal(at(`vstack({}, listStatus({ loading }))`, "listStatus", ["hstack", "vstack"]), "vstack");
});

test("the kinds sharing a node's place come from its children", () => {
  const tree = node({
    id: 1,
    type: "vstack",
    props: { debug_src: "6:5" },
    children: [
      node({ id: 2, props: { debug_src: "5:5" } }),
      node({ id: 3, type: "hstack", props: { debug_src: "6:5" }, children: [node({ id: 4, type: "button", props: { debug_src: "6:5" } })] }),
    ],
  });
  assert.deepEqual(chainOf(tree), ["button", "hstack", "vstack"]);
  assert.deepEqual(chainOf(tree.children![1]), ["button", "hstack"]);
  assert.deepEqual(chainOf(tree.children![0]), ["label"]);
  // The same prop on the hstack and its button are two edits, not a conflict.
  tree.children![1].props.wrap = true;
  tree.children![1].overridden = { wrap: false };
  tree.children![1].children![0].props.wrap = false;
  tree.children![1].children![0].overridden = { wrap: true };
  const { edits, problems } = editsFrom(tree);
  assert.deepEqual(problems, []);
  assert.deepEqual(
    edits.map((e) => [e.node, e.value, e.chain]),
    [
      ["hstack #3", true, ["button", "hstack"]],
      ["button #4", false, ["button"]],
    ],
  );
});

test("saving an hstack's wrap writes it into the hstack's call in the source", () => {
  const dir = mkdtempSync(join(tmpdir(), "ui-save-"));
  try {
    mkdirSync(join(dir, "src"));
    mkdirSync(join(dir, "dist"));
    writeFileSync(join(dir, "src", "main.ts"), music);
    // Bundle line 1, column 1 is the source's `button(` (line 6, column 5).
    writeFileSync(join(dir, "dist", "app.js.map"), JSON.stringify({ version: 3, sources: ["../src/main.ts"], mappings: "AAKI" }));
    const tree = node({
      id: 1,
      type: "hstack",
      props: { debug_src: "1:1", wrap: true },
      overridden: { wrap: false },
      children: [node({ id: 2, type: "button", props: { debug_src: "1:1" } })],
    });
    const { edits } = editsFrom(tree);
    const { outcomes, files } = save(dir, edits, true);
    assert.deepEqual(
      outcomes.map((o) => [o.where, o.error]),
      [["src/main.ts:4", undefined]],
    );
    assert.equal([...files.values()][0], music.replace('align: "center" }', 'align: "center", wrap: true }'));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
