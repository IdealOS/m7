// The photo grid against a fake app-host: when the number of columns changes, as
// the window is resized, the list stays, its rows' tiles are made again, and the
// rows it scrolls to (where the first photo shown has moved) are made with them,
// all in one commit, so no frame shows the grid without its photos.

import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";

import type { ListControl, UiNode } from "moxonkit";
import type { Photo } from "../src/photos.ts";

// The app's bundler resolves `moxonkit` to the SDK's source; so does this.
const sdkUrl = new URL("../../../sdk/src/index.ts", import.meta.url).href;
registerHooks({
  resolve: (specifier, context, next) => next(specifier === "moxonkit" ? sdkUrl : specifier, context),
});
const { listControl, openWindow, signal } = await import("moxonkit");
/** What of the library the grid uses. */
type Lib = {
  photos: () => Photo[];
  open: (index: number) => void;
  album: () => { id: string } | undefined;
  picked: () => ReadonlySet<string>;
  picking: () => boolean;
  togglePick: (id: string) => void;
  remove: (photos: readonly Photo[]) => void;
  askErase: (photos: readonly Photo[]) => void;
  synced: () => boolean;
};
/** A library showing `photos`, with no album open and nothing picked. */
const libOf = (photos: Photo[]): Lib => ({
  photos: () => photos,
  open: () => {},
  album: () => undefined,
  picked: () => new Set(),
  picking: () => false,
  togglePick: () => {},
  remove: () => {},
  askErase: () => {},
  synced: () => false,
});
// Loaded by URL so the tests' type check (with Node's types) leaves out the
// grid and the library, which are typed for the app's runtime.
const grid: {
  photoGrid: (lib: Lib, cols: () => number, control: ListControl, onFirst: (index: number) => void) => UiNode;
  rowFor: (lib: Lib, cols: number, index: number) => number;
} = await import(new URL("../src/grid.ts", import.meta.url).href);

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

const tick = () => new Promise((r) => setTimeout(r, 0));

test("the photo grid keeps its list and makes the rows it scrolls back to when the columns change", async () => {
  const host = new FakeHost();
  (globalThis as { __moxon?: unknown }).__moxon = host;
  // A hundred photos with no date: one section, so a row holds `cols` of them.
  const photos: Photo[] = Array.from({ length: 100 }, (_, i) => ({ id: `p${i}`, blob: `b${i}` }));
  const lib = libOf(photos);
  const [cols, setCols] = signal(4);
  const control = listControl();
  let first = 0;
  const opened = openWindow({ title: "Photos" }, () => grid.photoGrid(lib, cols, control, (i) => (first = i)));
  host.streams[0].part({ kind: "opened", window: 3, width: 1000, height: 800 });
  await opened;
  await tick();
  const list = host.commits.flat().find((op) => op.op === "create" && op.type === "vlist");
  assert.ok(list?.id !== undefined);
  const rowsMade = () =>
    host.commits
      .flat()
      .filter((op) => op.op === "set" && typeof op.props?.index === "number")
      .map((op) => op.props?.index);

  // Scrolled down so photo 40 (row 10, four across) is first.
  host.streams[0].part({ kind: "event", node: list.id, event: "range", value: [10, 13] });
  await tick();
  assert.equal(first, 40);
  const shown = host.commits
    .flat()
    .filter((op) => op.op === "insert" && op.parent === list.id)
    .map((op) => op.child);

  // Two across, as Photos does it: the columns change, then it scrolls to the
  // row photo 40 is now on (20).
  host.commits.length = 0;
  setCols(2);
  control.scrollTo(grid.rowFor(lib, cols(), first));
  await tick();
  assert.equal(host.commits.length, 1, "one commit");
  const ops = host.commits[0];
  const destroyed = new Set(ops.filter((op) => op.op === "destroy").map((op) => op.id));
  assert.ok(!destroyed.has(list.id), "the list stays");
  for (const row of shown) assert.ok(!destroyed.has(row), `row ${row} stays until the compositor says`);
  assert.ok(ops.some((op) => op.op === "set" && op.id === list.id && op.props?.scroll_to_row === 20));
  assert.ok(ops.some((op) => op.op === "set" && op.id === list.id && op.props?.count === 50), "fifty rows of two");
  // Rows 7 to 16 were made already (10 to 13, and three either side).
  assert.deepEqual(rowsMade(), [17, 18, 19, 20, 21, 22, 23, 24, 25, 26], "the rows from 20, and three either side");
});

test("an album is a grid in its own order, with no months", () => {
  // Photos from different months: the library splits them, the album doesn't.
  const photos: Photo[] = Array.from({ length: 7 }, (_, i) => ({ id: `p${i}`, blob: `b${i}`, taken: Date.UTC(2024, i, 15) }));
  const library = libOf(photos);
  assert.equal(grid.rowFor(library, 3, 6), 6, "each month a row of its own");
  const album: Lib = { ...library, album: () => ({ id: "a" }) };
  assert.equal(grid.rowFor(album, 3, 6), 2, "three across: rows 0, 1 and 2");
});

test("a turned photo's tile is turned", async () => {
  const host = new FakeHost();
  (globalThis as { __moxon?: unknown }).__moxon = host;
  const photos: Photo[] = [
    { id: "p0", blob: "b0", turn: 1 },
    { id: "p1", blob: "b1" },
  ];
  const lib = libOf(photos);
  const opened = openWindow({ title: "Photos" }, () => grid.photoGrid(lib, () => 4, listControl(), () => {}));
  host.streams[0].part({ kind: "opened", window: 3, width: 1000, height: 800 });
  await opened;
  await tick();
  const list = host.commits.flat().find((op) => op.op === "create" && op.type === "vlist");
  host.streams[0].part({ kind: "event", node: list?.id, event: "range", value: [0, 1] });
  await tick();
  // A reactive prop is set just after its node is made.
  const ops = host.commits.flat();
  const turnOf = (blob: string) => {
    const id = ops.find((op) => op.op === "create" && op.type === "image" && op.props?.blob === blob)?.id;
    return ops.filter((op) => op.id === id && op.props?.turn !== undefined).at(-1)?.props?.turn;
  };
  assert.equal(turnOf("b0"), 1);
  assert.equal(turnOf("b1"), 0);
});

test("a tile's menu deletes its photo, or all those picked when it's one of them", async () => {
  const host = new FakeHost();
  (globalThis as { __moxon?: unknown }).__moxon = host;
  const photos: Photo[] = ["p0", "p1", "p2"].map((id) => ({ id, blob: `b-${id}` }));
  const asked: [string, string[]][] = [];
  const lib: Lib = {
    ...libOf(photos),
    picked: () => new Set(["p0", "p2"]),
    remove: (ps) => asked.push(["delete", ps.map((p) => p.id)]),
    askErase: (ps) => asked.push(["erase", ps.map((p) => p.id)]),
    synced: () => true,
  };
  const opened = openWindow({ title: "Photos" }, () => grid.photoGrid(lib, () => 4, listControl(), () => {}));
  host.streams[0].part({ kind: "opened", window: 3, width: 1000, height: 800 });
  await opened;
  await tick();
  const list = host.commits.flat().find((op) => op.op === "create" && op.type === "vlist");
  host.streams[0].part({ kind: "event", node: list?.id, event: "range", value: [0, 1] });
  await tick();
  const choose = (blob: string, what: string) => {
    const ops = host.commits.flat();
    const image = ops.find((op) => op.op === "create" && op.type === "image" && op.props?.blob === blob)?.id;
    const parentOf = (child?: number) => ops.find((op) => op.op === "insert" && op.child === child)?.parent;
    const id = parentOf(parentOf(image));
    host.streams[0].part({ kind: "event", node: id, event: "context", value: what });
  };
  choose("b-p1", "Delete");
  choose("b-p2", "Delete");
  choose("b-p0", "Delete permanently from all devices…");
  assert.deepEqual(asked, [["delete", ["p1"]], ["delete", ["p0", "p2"]], ["erase", ["p0", "p2"]]]);
});
