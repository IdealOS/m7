import assert from "node:assert/strict";
import { test } from "node:test";
import { restacked } from "../../../sdk/src/shapes.ts";
import { edited, joined, start, undo } from "../src/history.ts";
import { changeTo, drawn } from "../src/mirror.ts";
import { edit, lookFor, para, type Para, type Paras, PLAIN } from "../src/model.ts";
import { anchors, boxable, dropped, kept, made, mergedThings, pageAdded, pageRemoved, pagesFor, pinnedTo, type Placed, placedPatch, placedPicture, readPlaced, readSheets, roomFor, textBox, type Things, unflowed } from "../src/placed.ts";

const p = (id: string, text: string): Para => para({ id, runs: text ? [{ text, look: PLAIN }] : [] });
const DOC: Paras = [p("a", "One"), p("b", "Two"), p("c", "Three")];
const on = (what: Placed["on"], more: Partial<Placed> = {}): Placed => ({ ...made("Rectangle", { para: "a" }, 600), on: what, ...more });
const typed = (paras: Paras, at: number, insert: string, remove = 0) => edit(paras, { at, remove, insert }, lookFor(paras, at));

/** `patch` merged into `data`, as db does it. */
function merge(data: unknown, patch: unknown): unknown {
  if (typeof patch !== "object" || patch === null || Array.isArray(patch)) return patch;
  const out: Record<string, unknown> = { ...(typeof data === "object" && data !== null && !Array.isArray(data) ? data : {}) };
  for (const [k, v] of Object.entries(patch)) {
    if (v === null) delete out[k];
    else out[k] = merge(out[k], v);
  }
  return out;
}
const saved = (things: Things) => merge({}, placedPatch([], things)) as Record<string, unknown>;

test("what's saved is what's read back, in its order", () => {
  const things = [on({ page: 2 }, { behind: true, rotate: 30 }), made("Arrow", { para: "b" }, 600), placedPicture("f".repeat(64), 300, 200, { para: "c" }, 40), made("Ellipse", { para: "a" }, 600)];
  assert.deepEqual(readPlaced(saved(things)), things);
  assert.equal(placedPatch(things, readPlaced(saved(things))), null);
});

test("pinning to a page leaves nothing of the paragraph it went with", () => {
  const was = on({ para: "b" }, { behind: true });
  const { behind: _, ...rest } = was;
  const now: Placed = { ...rest, on: { page: 1 } };
  const after = merge(saved([was]), placedPatch([was], [now]));
  assert.deepEqual(readPlaced(after as Record<string, unknown>), [now]);
});

test("what no version of Writer wrote is read with care", () => {
  const good = { kind: "rect", x: 1, y: 2, w: 3, h: 4 };
  const placed = {
    lost: { ...good }, far: { ...good, on: { page: 1e9 } }, odd: { ...good, on: { page: "x" }, behind: "yes" }, bad: { kind: "rect" }, group: { ...good, kind: "group", parts: [] }, none: null,
  };
  const read = readPlaced({ placed, stack: ["far", 7, "gone", "far"] });
  assert.deepEqual(read.map((t) => [t.id, t.on, t.behind]), [["far", { page: 999 }, undefined], ["lost", { page: 0 }, undefined], ["odd", { page: 0 }, undefined]]);
  assert.deepEqual(readPlaced({ placed: [], stack: "x" }), []);
});

test("two devices each move a different thing, and both stay", () => {
  const [a, b] = [on({ page: 0 }, { id: "x1" }), on({ page: 0 }, { id: "x2" })];
  const [mine, theirs] = [{ ...a, x: 500 }, { ...b, y: 700 }];
  assert.deepEqual(mergedThings([a, b], [mine, b], [a, theirs]), [mine, theirs]);
  const data = merge(merge(saved([a, b]), placedPatch([a, b], [mine, b])), placedPatch([a, b], [a, theirs]));
  assert.deepEqual(readPlaced(data as Record<string, unknown>), [mine, theirs]);
});

test("what went with a paragraph that's deleted goes with the one before, or after", () => {
  const things = [on({ para: "a" }), on({ para: "b" }), on({ page: 3 })];
  const gone = (paras: Paras) => kept(things, DOC, paras).map((t) => t.on);
  assert.deepEqual(gone([DOC[0]!, DOC[2]!]), [{ para: "a" }, { para: "a" }, { page: 3 }]);
  assert.deepEqual(gone([DOC[2]!]), [{ para: "c" }, { para: "c" }, { page: 3 }]);
  assert.equal(kept(things, DOC, [...DOC, p("d", "")]), things, "the same if nothing's lost");
});

test("a return at a paragraph's start takes what goes with it down too, one in its middle doesn't", () => {
  const things = [on({ para: "b" })];
  const down = typed(DOC, 4, "\n");
  assert.deepEqual(kept(things, DOC, down)[0]!.on, { para: down[2]!.id });
  const split = typed(DOC, 5, "\n");
  assert.deepEqual(kept(things, DOC, split)[0]!.on, { para: "b" });
});

test("a thing let go is pinned where it is, and doesn't move", () => {
  const place = { page: 1, page_x: 0, page_y: 300, para: 2, para_x: 0, para_y: 40 };
  const t = on({ para: "a" }, { x: 10, y: 20 });
  const went = dropped(t, { object: t.id, x: 15, y: 60, on: place }, DOC);
  assert.deepEqual([went.x, went.y, went.on], [15, 20, { para: "c" }]);
  const page = dropped({ ...t, on: { page: 0 } }, { object: t.id, y: 360, on: place }, DOC);
  assert.deepEqual([page.y, page.on], [60, { page: 1 }]);
  assert.deepEqual(pinnedTo(t, place, DOC, true).on, { page: 1 });
  // The paper there may be wider, and start further left.
  const wider = { ...place, page_x: -120, para_x: -120 };
  assert.deepEqual([pinnedTo(t, wider, DOC, true).x, pinnedTo(t, wider, DOC, false).x], [130, 130]);
});

test("only paragraphs something goes with have a name, and there are pages enough", () => {
  const things = [on({ para: "b" }), on({ page: 4 })];
  const room = { w: 600, h: 800 };
  const [was, now] = [drawn(DOC, room), drawn(DOC, room, anchors(things))];
  assert.deepEqual(now.map((d) => d.shape.name), [undefined, "b", undefined]);
  const { change, shift } = changeTo(was, now)!;
  assert.deepEqual([change.at, change.remove, change.insert.length, shift], [1, 1, 1, null]);
  assert.deepEqual([pagesFor(things), pagesFor([])], [5, 1]);
});

test("undo takes back what was done on the page and in the text, and not what came from elsewhere", () => {
  const [a, b] = [on({ page: 0 }, { id: "x1" }), on({ para: "b" }, { id: "x2" })];
  let h = start(DOC, [a]);
  h = edited(h, { ...h.now, placed: [a, b] });
  const theirs = { ...a, x: 900 };
  // Elsewhere, "b" was deleted and the first thing moved.
  h = joined(h, { paras: DOC, tables: {}, placed: [a] }, { paras: [DOC[0]!, DOC[2]!], tables: {}, placed: [theirs] });
  assert.deepEqual(h.now.placed, [theirs, { ...b, on: { para: "a" } }]);
  assert.deepEqual(undo(h).now.placed, [theirs]);
});

test("things go up and down among the rest", () => {
  const all = ["a", "b", "c"].map((id) => on({ page: 0 }, { id }));
  const ids = (where: Parameters<typeof restacked>[2], id: string) => restacked(all, [id], where).map((t) => t.id).join("");
  assert.deepEqual([ids("front", "a"), ids("forward", "a"), ids("backward", "c"), ids("back", "c"), ids("front", "c")], ["bca", "bac", "acb", "cab", "abc"]);
});

const boxed = (paras: Paras, more: Partial<Placed> = {}): Placed => ({ ...textBox({ para: "a" }, 600), paras, ...more });

test("a text box's paragraphs are kept with it, and only what's changed in them is saved", () => {
  const was = [boxed([p("x", "In a box"), { ...p("y", "Second"), list: "bullet" }])];
  assert.deepEqual(readPlaced(saved(was)), was);
  assert.equal(placedPatch(was, readPlaced(saved(was))), null);
  const now = [{ ...was[0]!, paras: typed(was[0]!.paras!, 2, "!") }];
  const patch = placedPatch(was, now) as { placed: Record<string, { blocks: object }>; stack?: unknown };
  assert.deepEqual(Object.keys(patch), ["placed"]);
  assert.deepEqual(Object.keys(patch.placed[was[0]!.id]!), ["blocks"]);
  assert.deepEqual(Object.keys(patch.placed[was[0]!.id]!.blocks), ["x"]);
  assert.deepEqual(readPlaced(merge(saved(was), patch) as Record<string, unknown>), now);
  // Taken out of it, one is gone from the document too.
  const less = [{ ...was[0]!, paras: was[0]!.paras!.slice(1) }];
  assert.deepEqual(readPlaced(merge(saved(was), placedPatch(was, less)) as Record<string, unknown>), less);
});

test("a box always has a paragraph, and no pictures or page breaks", () => {
  const picture = para({ picture: { blob: "f".repeat(64), w: 10, h: 10 } });
  assert.deepEqual(boxable([picture, { ...p("x", "Hi"), break: true }]), [p("x", "Hi")]);
  assert.equal(readPlaced(saved([boxed([picture])]))[0]!.paras!.length, 1);
});

test("one box moved here, written in there and widened elsewhere has all of it", () => {
  const base = [boxed([p("x", "One"), p("y", "Two")])];
  const [b] = [base[0]!];
  const mine = [{ ...b, x: b.x + 40, paras: typed(b.paras!, 3, "!") }];
  const theirs = [{ ...b, w: 300, paras: typed(b.paras!, 7, "?") }];
  const [now] = mergedThings(base, mine, theirs);
  assert.deepEqual([now!.x, now!.w, now!.paras!.map((q) => q.runs[0]!.text)], [b.x + 40, 300, ["One!", "Two?"]]);
  // Moved on both, it's where it was put here, and not half of each.
  const [both] = mergedThings(base, [{ ...b, x: 5 }], [{ ...b, y: 90, on: { page: 1 } }]);
  assert.deepEqual([both!.x, both!.y, both!.on], [5, b.y, b.on]);
});

test("undo goes back to the box that was typed in", () => {
  const box = boxed([p("x", "")]);
  const at = (n: number) => ({ id: box.id, selection: [n, n] as const });
  let h = start(DOC, [box]);
  h = edited(h, { ...h.now, placed: [{ ...box, paras: typed(box.paras!, 0, "Hi") }], box: at(2) });
  h = edited(h, { ...h.now, paras: typed(DOC, 0, "x"), selection: [1, 1], box: undefined });
  h = undo(h);
  assert.deepEqual([h.now.box, h.now.paras], [at(2), DOC]);
  assert.deepEqual(undo(h).now.placed, [box]);
});

test("the text leaves room for the upright box round a thing, and a little over", () => {
  const t = on({ page: 0 }, { x: 0, y: 100, w: 200, h: 100, stroke: "none", wrap: "apart" });
  assert.deepEqual(roomFor(t), { object: t.id, on: { page: 0 }, y: 92, h: 116 });
  const turned = roomFor({ ...t, rotate: 90 });
  assert.deepEqual([Math.round(turned.y), Math.round(turned.h)], [42, 216]);
  assert.deepEqual(readPlaced(saved([t])), [t]);
  // Beside it as well, it has a left and a width.
  const round = { ...t, x: 50, wrap: "around" as const };
  assert.deepEqual(roomFor(round), { object: t.id, on: { page: 0 }, x: 42, y: 92, w: 216, h: 116 });
  const up = roomFor({ ...round, rotate: 90 });
  assert.deepEqual([up.x, up.w].map((n) => Math.round(n!)), [92, 116]);
  assert.deepEqual(readPlaced(saved([round])), [round]);
});

test("without flowing text everything stays where it is, on its page", () => {
  const things = [on({ para: "a" }, { id: "t1", y: 5, wrap: "apart" }), on({ page: 2 }, { id: "t2", behind: true, y: 7 })];
  const now = unflowed(things, { a: { page: 1, y: 100 } });
  assert.deepEqual(now.map((t) => [t.id, t.y, t.on, t.behind, t.wrap]), [["t2", 7, { page: 2 }, undefined, undefined], ["t1", 105, { page: 1 }, undefined, "apart"]]);
  assert.equal(pagesFor(now), 3);
});

test("pages are put in and taken out with what's on them", () => {
  const things = [0, 1, 2].map((page) => on({ page }, { id: `t${page}` }));
  const where = (list: Things) => list.map((t) => [t.id, "page" in t.on ? t.on.page : -1]);
  assert.deepEqual(where(pageAdded(things, 0)), [["t0", 0], ["t1", 2], ["t2", 3]]);
  assert.deepEqual(where(pageRemoved(things, 1)), [["t0", 0], ["t2", 1]]);
});

test("having no flowing text can be undone, and is merged", () => {
  const base = { paras: DOC, placed: [], tables: {}, sheets: undefined };
  let h = start(DOC);
  h = edited(h, { ...h.now, sheets: 2 });
  assert.equal(undo(h).now.sheets, undefined);
  assert.equal(joined(h, base, { ...base, paras: typed(DOC, 0, "x") }).now.sheets, 2);
  assert.equal(joined(start(DOC), base, { ...base, sheets: 3 }).now.sheets, 3);
  assert.deepEqual([undefined, null, "2", 0, 2.4].map(readSheets), [undefined, undefined, undefined, 1, 2]);
});
