import assert from "node:assert/strict";
import { test } from "node:test";

import type { InspectNode } from "@idealos/sdk";
import {
  fileName,
  hint,
  installedAt,
  installedListing,
  joinPath,
  lineRange,
  parsePlace,
  placeOf,
  repoListing,
  sameTarget,
  sourceTitle,
  syntaxOf,
  type SourceTarget,
} from "../src/source.ts";

const style = { color: "#000000ff", font_family: ["Inter"], font_size: 14, font_weight: 400 };
const node = (props: Record<string, unknown>, system = false, children: InspectNode[] = [], type = "label"): InspectNode =>
  ({ id: 4, type, props, style, system, children }) as InspectNode;

test("a node's place is where it was made, with the kinds made there", () => {
  assert.deepEqual(placeOf(node({ debug_src: "40:12" })), { node: 4, src: "40:12", chain: ["label"] });
  const stack = node({ debug_src: "a.ts:2:1" }, false, [node({ debug_src: "a.ts:2:1" }, false, [], "button")], "hstack");
  assert.deepEqual(placeOf(stack)?.chain, ["button", "hstack"]);
  for (const n of [undefined, node({}), node({ debug_src: "" }), node({ debug_src: "40:12" }, true)]) assert.equal(placeOf(n), undefined);
});

test("only another window, node, place or way to read it is something else to show", () => {
  const place = { node: 4, src: "a.ts:2:1", chain: ["label"] };
  const t: SourceTarget = { window: 3, dev: false, node: 4, place };
  assert.ok(sameTarget(t, { ...t, place: { ...place, chain: ["button", "label"] } }), "its children come and go");
  for (const other of [{ window: 5 }, { dev: true }, { node: 6 }, { place: undefined }, { place: { ...place, src: "a.ts:9:1" } }])
    assert.ok(!sameTarget(t, { ...t, ...other }), JSON.stringify(other));
  assert.ok(!sameTarget(undefined, t));
});

test("what to do with no file shown", () => {
  assert.match(hint(undefined), /node in the Layout tab/);
  assert.match(hint(node({ debug_src: "1:1" }, true)), /compositor drew/);
  assert.match(hint(node({})), /wasn't built/);
  assert.equal(hint(node({ debug_src: "1:1" })), "Choose a file on the left.");
});

test("a place names a file, unless it's in a bundle", () => {
  assert.deepEqual(parsePlace("apps/notes/src/main.ts:12:5"), { file: "apps/notes/src/main.ts", line: 12, col: 5 });
  assert.deepEqual(parsePlace("apps/notes/src/main.ts:12"), { file: "apps/notes/src/main.ts", line: 12, col: 1 });
  for (const bundle of ["40:12", "40", "", "main.ts"]) assert.equal(parsePlace(bundle), undefined, bundle);
});

test("both ways of reading give the app's own files by the same paths", () => {
  const files = ["apps/notes/src/list.ts", "apps/notes/src/main.ts"];
  const repo = repoListing({ app: "apps/notes", files: ["src/list.ts", "src/main.ts"] });
  const installed = installedListing({
    app: "org.idealos.notes",
    entry: "apps/notes/src/main.ts",
    files: [...files, "apps/notes-two/src/main.ts", "sdk/src/index.ts"],
  });
  assert.deepEqual(repo, { app: "apps/notes", files });
  assert.deepEqual(installed, repo, "without the SDK's");
  assert.equal(fileName(repo, files[1]!), "src/main.ts");
  assert.equal(fileName(repo, "sdk/src/ui.ts"), "sdk/src/ui.ts");
  assert.equal(joinPath("apps/notes", "../../sdk/src/ui.ts"), "sdk/src/ui.ts");
});

test("an installed file is shown at the call that made the node, not the last one in its arguments", () => {
  const text = 'hstack(\n  { gap: 4 },\n  button({ label: "Go" }),\n);\n';
  // QuickJS gives the hstack its last argument's place, the `button(`.
  const at = parsePlace("apps/x/src/main.ts:3:3")!;
  const place = (chain: string[]) => ({ node: 4, src: "apps/x/src/main.ts:3:3", chain });
  assert.equal(installedAt(place(["button"]), at, text).line, 3);
  assert.equal(installedAt(place(["button", "hstack"]), at, text).line, 1);
  assert.equal(installedAt(place(["button", "hstack"]), { ...at, line: 90 }, text).line, 90, "no such line: as given");
});

test("the title says the file, its line if it has one, and whether it's stale", () => {
  const s = { path: "apps/notes/src/main.ts", line: 7, text: "", stale: false };
  assert.equal(sourceTitle(s), "apps/notes/src/main.ts:7");
  assert.equal(sourceTitle({ ...s, line: undefined }), "apps/notes/src/main.ts");
  assert.match(sourceTitle({ ...s, stale: true }), /line may be off/);
});

test("a file is styled by its extension", () => {
  assert.deepEqual(["a.ts", "a.css", "a.json", "a.js", "a.wgsl", "a"].map(syntaxOf), ["typescript", "css", "json", "javascript", null, null]);
});

test("a line's place in the text, in characters", () => {
  const text = "one\ntwo 😀\nthree";
  assert.deepEqual(lineRange(text, 1), [0, 3]);
  assert.deepEqual(lineRange(text, 2), [4, 9], "the emoji is one character");
  assert.deepEqual(lineRange(text, 3), [10, 15]);
  assert.deepEqual(lineRange(text, 9), [15, 15]);
});
