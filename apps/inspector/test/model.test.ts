import assert from "node:assert/strict";
import { test } from "node:test";

import type { InspectNode, InspectWindow } from "@idealos/sdk";
import {
  backgroundLine,
  bytes,
  choiceOf,
  describe,
  editable,
  editorFor,
  NO_CHOICE,
  stepped,
  find,
  formatValue,
  matchIcons,
  memoryLine,
  others,
  parseValue,
  pickWindow,
  items,
  ancestors,
  type Item,
  saveLine,
  saveSummary,
  windowName,
} from "../src/model.ts";

const style = { color: "#000000ff", font_family: ["Inter"], font_size: 14, font_weight: 400 };
const rect = { x: 0, y: 0, w: 10, h: 10 };

/** A node with just what a test needs. */
function n(over: Partial<InspectNode> & Pick<InspectNode, "id" | "type">): InspectNode {
  return { props: {}, style, rect, ...over };
}

const tree = n({
  id: 1,
  type: "group",
  children: [
    n({
      id: 2,
      type: "vstack",
      props: { debug: "noteList", padding: 8 },
      children: [
        n({ id: 3, type: "label", props: { debug: "noteList", text: "Groceries" } }),
        n({
          id: 4,
          type: "button",
          props: { debug: "noteRow", label: "Play", icon: "play" },
          overridden: { label: "Go", icon: null },
        }),
        n({ id: 5, type: "label", props: { text: "x".repeat(50), hidden: true }, rect: null }),
      ],
    }),
  ],
});

test("a tree is items, with debug names where they change, sizes, edits and what isn't drawn", () => {
  type Flat = [number, number, string, string, boolean, boolean];
  const flat = (i: Item, depth = 0): Flat[] => [
    [i.id, depth, i.text, i.size, i.edited, i.hidden],
    ...i.children.flatMap((c) => flat(c, depth + 1)),
  ];
  const size = `${rect.w} × ${rect.h}`;
  assert.deepEqual(flat(items(tree)), [
    [1, 0, "group #1", size, false, false],
    [2, 1, "noteList: vstack #2", size, false, false],
    [3, 2, 'label #3 "Groceries"', size, false, false],
    [4, 2, 'noteRow: button #4 "Play"', size, true, false],
    [5, 2, `label #5 "${"x".repeat(40)}…"`, "", false, true],
  ]);
  assert.deepEqual(ancestors(tree, 4), [1, 2], "what a node is inside of, outermost first");
  assert.deepEqual(ancestors(tree, 1), []);
  assert.equal(ancestors(tree, 99), undefined);
  assert.equal(find(tree, 4)?.type, "button");
  assert.equal(find(tree, 99), undefined);
  assert.equal(describe(n({ id: 7, type: "rect", system: true })), "rect sys 7");
});

test("editable props: what the node has, what suits its kind, in the protocol's order", () => {
  const button = find(tree, 4)!;
  assert.deepEqual(editable(button), ["label", "icon", "class", "color", "text_color", "size", "w", "h", "grow", "hidden"]);
  // A stack gets layout; the SDK's debug name isn't editable.
  assert.deepEqual(editable(find(tree, 2)!), ["class", "align", "justify", "wrap", "padding", "gap", "w", "h", "grow", "hidden"]);
  // `name` only on an icon node; nothing on the compositor's own.
  assert.ok(editable(n({ id: 8, type: "icon", props: { name: "music" } })).includes("name"));
  assert.ok(!editable(n({ id: 9, type: "label", props: { name: "x" } })).includes("name"));
  assert.deepEqual(editable(n({ id: 10, type: "label", system: true })), []);
});

test("typed text: as it is for text props, JSON for numbers, and empty removes", () => {
  assert.equal(parseValue("text", "42"), "42");
  assert.equal(parseValue("label", "true"), "true");
  assert.equal(parseValue("size", "20"), 20);
  assert.equal(parseValue("hidden", "true"), true);
  assert.deepEqual(parseValue("padding", "[4, 8]"), [4, 8]);
  assert.equal(parseValue("gap", "0.5rem"), "0.5rem");
  assert.equal(parseValue("w", "fill"), "fill");
  assert.equal(parseValue("w", "50%"), "50%");
  assert.equal(parseValue("icon", ""), null);
  assert.equal(formatValue("Play"), "Play");
  assert.equal(formatValue(20), "20");
  assert.equal(formatValue([4, 8]), "[4,8]");
  assert.equal(formatValue(undefined), "");
  assert.equal(formatValue(null), "");
});

test("windows: the Inspector's own left out, and the chosen one kept while it's open", () => {
  const w = (window: number, title: string, owner?: string): InspectWindow => ({
    window,
    title,
    owner,
    rect,
    workspace: 1,
    active: false,
  });
  const all = [w(3, "Inspector", "org.idealos.inspector"), w(1, "Counter", "conn:33"), w(2, "Shell")];
  const shown = others(all, 3);
  assert.deepEqual(shown.map((x) => x.window), [1, 2]);
  assert.equal(windowName(shown[0]), "Counter · conn:33 #1");
  assert.equal(windowName(shown[1]), "Shell · system #2");
  assert.equal(pickWindow(shown, 2), 2, "still open: kept");
  assert.equal(pickWindow(shown, 9), 1, "gone: the frontmost");
  assert.equal(pickWindow(shown, undefined), 1);
  assert.equal(pickWindow([], 1), undefined);
});

test("icon search: the name itself, then names starting with it, then a later word, then anywhere", () => {
  const names = ["arrow-down", "arrow-up", "cloud-upload", "cup-soda", "pop-up", "up", "upload"];
  assert.deepEqual(matchIcons(names, "up"), ["up", "upload", "arrow-up", "cloud-upload", "pop-up", "cup-soda"]);
  assert.deepEqual(matchIcons(names, "  Arrow UP "), ["arrow-up"], "spaces stand for hyphens, any case");
  assert.deepEqual(matchIcons(names, ""), names, "nothing typed: all of them, in order");
  assert.deepEqual(matchIcons(names, "zebra"), []);
});

test("a window's memory: its nodes, then the bytes it has, as Monitor shows bytes", () => {
  assert.equal(memoryLine({ nodes: 412, buffer: 8 * 2 ** 20, images: 1536, surfaces: 0 }), "412 nodes · buffer 8.0 MB · images 1.5 KB");
  assert.equal(memoryLine({ nodes: 7, buffer: 0, images: 0, surfaces: 0 }), "7 nodes");
  assert.equal(memoryLine({ nodes: 1234, buffer: 1536, images: 0, surfaces: 0 }, "de-DE"), "1.234 nodes · buffer 1,5 KB");
  assert.equal(memoryLine({ nodes: 0, buffer: 0, images: 0, surfaces: 0 }), "", "not counted");
  assert.equal(memoryLine(undefined), "");
  assert.deepEqual([bytes(0), bytes(1023), bytes(10 * 2 ** 20), bytes(12_345_678)], ["0 B", "1023 B", "10 MB", "12 MB"]);
});

test("a save's report: a sentence for the whole, a line for each change", () => {
  const saved = { saved: true, what: 'label #2 text = "Hi"', where: "src/main.ts:7" };
  const computed = { saved: false, what: 'label #3 text = "Total"', where: "src/main.ts:8", error: "computed by a function" };
  const untried = { saved: false, what: "label #8 text", error: "no SDK place" };
  assert.equal(saveLine(saved), 'src/main.ts:7  label #2 text = "Hi"');
  assert.equal(saveLine(computed), 'src/main.ts:8  label #3 text = "Total": computed by a function');
  assert.equal(saveLine(untried), "label #8 text: no SDK place");

  const items = [saved, computed, untried];
  assert.equal(
    saveSummary({ app: "apps/notes", dry_run: false, items }),
    "Saved 1 of 3 changes to apps/notes. Rebuild the app to run it from the source.",
  );
  assert.equal(saveSummary({ app: "apps/notes", dry_run: true, items }), "Would save 1 of 3 changes to apps/notes.");
  assert.equal(saveSummary({ app: "apps/notes", dry_run: true, items: [saved] }), "Would save 1 of 1 change to apps/notes.");
  assert.equal(saveSummary({ app: "apps/notes", dry_run: false, items: [computed] }), "Saved none of 1 to apps/notes.");
  assert.equal(
    saveSummary({ app: "apps/notes", dry_run: false, items: [] }),
    "Nothing to save: no props in this window were changed.",
  );
});

test("each prop gets the editor that suits it", () => {
  assert.deepEqual(editorFor("label", "hidden"), { kind: "check" });
  assert.deepEqual(editorFor("label", "truncate"), { kind: "check" });
  assert.deepEqual(editorFor("hstack", "wrap"), { kind: "check" });
  assert.deepEqual(editorFor("vstack", "gap"), { kind: "number", step: 1 });
  assert.deepEqual(editorFor("label", "size"), { kind: "number", step: 1 });
  assert.deepEqual(editorFor("vstack", "align"), { kind: "choice", options: [NO_CHOICE, "start", "center", "end", "stretch"] });
  assert.deepEqual(editorFor("label", "align"), { kind: "choice", options: [NO_CHOICE, "left", "center", "right"] });
  assert.deepEqual(editorFor("hstack", "justify"), { kind: "choice", options: [NO_CHOICE, "start", "center", "end", "between", "around"] });
  assert.deepEqual(editorFor("label", "weight"), { kind: "choice", options: [NO_CHOICE, "normal", "bold"] });
  // w and h may be "fill" or "50%", and padding a list: those stay fields.
  for (const k of ["w", "h", "padding", "text", "color"]) assert.deepEqual(editorFor("vstack", k), { kind: "text" }, k);
});

test("steppers go by their step and stop at 0", () => {
  assert.equal(stepped(8, 1), 9);
  assert.equal(stepped(8, -1), 7);
  assert.equal(stepped(0, -1), 0);
  assert.equal(stepped(undefined, 1), 1, "unset counts from 0");
  assert.equal(stepped("fill", 1), 1);
  assert.equal(stepped(0.1, 0.2), 0.3, "no float dust");
  assert.equal(stepped("8px", 1), 9);
  assert.equal(stepped("0.5rem", 1), "0.5625rem", "a pixel more, still in rem");
  assert.equal(stepped("0rem", -1), "0rem");
});

test("a menu shows the prop's value, or the default for anything else", () => {
  const options = [NO_CHOICE, "start", "center"];
  assert.equal(choiceOf("center", options), "center");
  assert.equal(choiceOf(undefined, options), NO_CHOICE);
  assert.equal(choiceOf("sideways", options), NO_CHOICE);
});

test("the background line says what it costs, or why it's paused", () => {
  const snow = { kind: "snow", rate: 15.2, frames: 15, frame_ms: 31.04, share: 0.4656 };
  assert.equal(backgroundLine(null), "", "before the compositor has said");
  assert.equal(backgroundLine({ kind: "theme", frames: 0, frame_ms: 0, share: 0 }), "theme");
  assert.equal(backgroundLine(snow), "snow · 15 of 15 fps · 31.0 ms each · 47% of the time");
  assert.equal(backgroundLine({ ...snow, paused: "windows cover the desktop" }), "snow · paused: windows cover the desktop");
  assert.equal(backgroundLine({ ...snow, frames: 0, frame_ms: 0, share: 0 }), "snow · 0 of 15 fps");
});
