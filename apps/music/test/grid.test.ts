// The album grid against a fake app-host: when the number of columns changes, as
// the window is resized, the list stays and its rows' tiles are made again in
// one commit, so no frame shows the grid without its covers, and it scrolls to
// keep the album that was first in view on top.

import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";

import type { UiNode } from "moxonkit";
import type { Album } from "../src/library.ts";

// The app's bundler resolves `moxonkit` to the SDK's source; so does this.
const sdkUrl = new URL("../../../sdk/src/index.ts", import.meta.url).href;
registerHooks({
  resolve: (specifier, context, next) => next(specifier === "moxonkit" ? sdkUrl : specifier, context),
});
const { openWindow, signal } = await import("moxonkit");
// Loaded by URL so the tests' type check (with Node's types) leaves out the
// views, which are typed for the app's runtime (its timers, say).
const views: { albumGrid: (p: unknown, c: unknown, albums: () => Album[], cols: () => number, open: (a: Album) => void) => UiNode } = await import(
  new URL("../src/views.ts", import.meta.url).href
);
const { albumGrid } = views;

type Op = { op: string; id?: number; type?: string; parent?: number; child?: number; props?: Record<string, unknown> };

/** Stands in for app-host's `__moxon`, keeping the commits the window sends. */
class FakeHost {
  commits: Op[][] = [];
  streams: { part: (p: unknown) => void }[] = [];
  request(_to: string, method: string, params: unknown) {
    if (method === "commit") this.commits.push((params as { ops: Op[] }).ops);
    return Promise.resolve(null);
  }
  stream(_to: string, _method: string, _params: unknown, part: (p: unknown) => void) {
    this.streams.push({ part });
    return () => {};
  }
  exit() {}
}

/** The nodes `host` was asked to make, with the props they have now. */
function nodesOf(host: FakeHost): { id: number; type?: string; props: Record<string, unknown> }[] {
  const nodes = new Map<number, { id: number; type?: string; props: Record<string, unknown> }>();
  for (const op of host.commits.flat()) {
    if (op.id === undefined) continue;
    if (op.op === "create") nodes.set(op.id, { id: op.id, type: op.type, props: { ...op.props } });
    else if (op.op === "set") Object.assign(nodes.get(op.id)?.props ?? {}, op.props);
  }
  return [...nodes.values()];
}

const tick = () => new Promise((r) => setTimeout(r, 0));

test("the album grid keeps its list and its rows when the columns change", async () => {
  const host = new FakeHost();
  (globalThis as { __moxon?: unknown }).__moxon = host;
  const albums = Array.from({ length: 10 }, (_, i) => ({ key: `k${i}`, title: `Album ${i}`, artist: "Someone", tracks: [] }));
  const [cols, setCols] = signal(4);
  const opened = openWindow({ title: "Music" }, () => albumGrid({}, { eraseChoice: () => "Delete permanently…" }, () => albums, cols, () => {}));
  host.streams[0].part({ kind: "opened", window: 3, width: 800, height: 600 });
  await opened;
  await tick();
  const list = host.commits.flat().find((op) => op.op === "create" && op.type === "vlist");
  assert.ok(list?.id !== undefined);
  const counts = () =>
    host.commits
      .flat()
      .filter((op) => op.op === "set" && op.id === list.id && op.props?.count !== undefined)
      .map((op) => op.props?.count);
  assert.deepEqual(counts(), [3], "ten albums, four across");

  // The compositor says which rows show, and the app makes them.
  host.streams[0].part({ kind: "event", node: list.id, event: "range", value: [0, 2] });
  await tick();
  const rows = host.commits
    .flat()
    .filter((op) => op.op === "insert" && op.parent === list.id)
    .map((op) => op.child);
  assert.equal(rows.length, 3);

  // Narrower: three across. Everything changes in one commit, and the list and
  // its rows are still there.
  host.commits.length = 0;
  setCols(3);
  await tick();
  assert.equal(host.commits.length, 1, "one commit");
  const ops = host.commits[0];
  const destroyed = new Set(ops.filter((op) => op.op === "destroy").map((op) => op.id));
  assert.ok(!destroyed.has(list.id), "the list stays");
  for (const row of rows) assert.ok(!destroyed.has(row), `row ${row} stays`);
  assert.ok(!ops.some((op) => op.op === "create" && op.type === "vlist"), "no new list");
  assert.ok(destroyed.size > 0, "the old tiles go");
  const made = ops.filter((op) => op.op === "create" && op.type === "hstack").length;
  assert.equal(made, 4, "each row's tiles are made again, and the fourth row, all in the same commit");
  assert.deepEqual(counts(), [4], "four rows of three, in the same commit");
  assert.ok(ops.some((op) => op.op === "set" && op.id === list.id && op.props?.scroll_to_row === 0), "still at the top");
});

test("the album grid keeps the album first in view on top when the columns change", async () => {
  const host = new FakeHost();
  (globalThis as { __moxon?: unknown }).__moxon = host;
  const albums = Array.from({ length: 40 }, (_, i) => ({ key: `k${i}`, title: `Album ${i}`, artist: "Someone", tracks: [] }));
  const [cols, setCols] = signal(4);
  const opened = openWindow({ title: "Music" }, () => albumGrid({}, { eraseChoice: () => "Delete permanently…" }, () => albums, cols, () => {}));
  host.streams[0].part({ kind: "opened", window: 3, width: 800, height: 600 });
  await opened;
  await tick();
  const list = host.commits.flat().find((op) => op.op === "create" && op.type === "vlist");
  assert.ok(list?.id !== undefined);
  // Scrolled down: rows 5 to 7 show, so album 20 is first.
  host.streams[0].part({ kind: "event", node: list.id, event: "range", value: [5, 7] });
  await tick();

  // Two across: album 20 is on row 10 now. The grid scrolls there and makes
  // the rows it will show (10 to 12, and three either side; rows 2 to 9, the
  // last of ten, were made), in the same commit as the columns change.
  host.commits.length = 0;
  setCols(2);
  await tick();
  assert.equal(host.commits.length, 1, "one commit");
  const ops = host.commits[0];
  assert.ok(ops.some((op) => op.op === "set" && op.id === list.id && op.props?.scroll_to_row === 10));
  const rowsMade = ops.filter((op) => op.op === "set" && typeof op.props?.index === "number").map((op) => op.props?.index);
  assert.deepEqual(rowsMade, [10, 11, 12, 13, 14, 15]);
});

test("clicking an album's cover opens it, picture or not, as its title does", async () => {
  const host = new FakeHost();
  (globalThis as { __moxon?: unknown }).__moxon = host;
  const albums = [
    { key: "with", title: "With", artist: "Someone", artwork: "abc", tracks: [] },
    { key: "without", title: "Without", artist: "Someone", tracks: [] },
  ];
  const opened: string[] = [];
  const window = openWindow({ title: "Music" }, () => albumGrid({}, { eraseChoice: () => "Delete permanently…" }, () => albums, () => 2, (a) => opened.push(a.key)));
  host.streams[0].part({ kind: "opened", window: 3, width: 800, height: 600 });
  await window;
  await tick();
  const made = (type: string, props: Record<string, unknown> = {}) =>
    nodesOf(host)
      .filter((n) => n.type === type && Object.entries(props).every(([k, v]) => n.props[k] === v))
      .map((n) => n.id);
  host.streams[0].part({ kind: "event", node: made("vlist")[0], event: "range", value: [0, 0] });
  await tick();
  const click = (node: number | undefined) => {
    assert.ok(node !== undefined, "it was made");
    host.streams[0].part({ kind: "event", node, event: "click" });
  };
  click(made("image", { blob: "abc" })[0]);
  click(made("button", { label: "W", hidden: false })[0]);
  click(made("button", { label: "With" })[0]);
  assert.deepEqual(opened, ["with", "without", "with"]);
});

test("an album's title and artist take one line each, however long, so tiles are the same height", async () => {
  const host = new FakeHost();
  (globalThis as { __moxon?: unknown }).__moxon = host;
  const artist = "Pyotr Ilyich Tchaikovsky; Berliner Philharmoniker, Sir Simon Rattle";
  const albums = [{ key: "n", title: "The Nutcracker, Op. 71 (Complete Ballet in Two Acts)", artist, tracks: [] }];
  const window = openWindow({ title: "Music" }, () => albumGrid({}, { eraseChoice: () => "Delete permanently…" }, () => albums, () => 1, () => {}));
  host.streams[0].part({ kind: "opened", window: 3, width: 800, height: 600 });
  await window;
  await tick();
  const created = (type: string) => nodesOf(host).filter((n) => n.type === type);
  host.streams[0].part({ kind: "event", node: created("vlist")[0].id, event: "range", value: [0, 0] });
  await tick();
  const label = created("label").find((n) => n.props.text === artist);
  assert.equal(label?.props.truncate, true);
  // A button's label is always one line, cut off at its widest.
  const title = created("button").find((n) => n.props.label === albums[0].title);
  assert.equal(title?.props.max_w, 150);
});
