// The tree table: its rows flattened from what's open, children asked for only
// when a row opens (and fetched with loadChildren), and the widget's keyboard
// and selection, checked by the events a fake compositor sends it.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { SceneOp } from "../src/protocol.ts";
import {
  flattenTree,
  label,
  loadChildren,
  openWindow,
  signal,
  treeModel,
  treeTable,
  type TreeSource,
} from "../src/index.ts";

interface Node {
  path: string;
  kids?: Node[];
}

const n = (path: string, ...kids: Node[]): Node => (kids.length ? { path, kids } : { path });

// a ─ a/1 ─ a/1/x
//   └ a/2
// b
const data = [n("a", n("a/1", n("a/1/x")), n("a/2")), n("b")];

function source(roots: () => readonly Node[], asked: string[] = []): TreeSource<Node> {
  return {
    roots,
    key: (x) => x.path,
    hasChildren: (x) => (x.kids?.length ?? 0) > 0,
    children: (x) => {
      asked.push(x.path);
      return x.kids ?? [];
    },
  };
}

const shown = (rows: { kind: string; key: string; depth: number }[]) =>
  rows.map((r) => (r.kind === "item" ? `${"  ".repeat(r.depth)}${r.key}` : `${"  ".repeat(r.depth)}(${r.kind})`));

test("a tree shows its open rows' children, indented, and asks for no others", () => {
  const asked: string[] = [];
  const src = source(() => data, asked);
  assert.deepEqual(shown(flattenTree(src, () => false)), ["a", "b"]);
  assert.deepEqual(asked, [], "nothing closed is read");
  const rows = flattenTree(src, (k) => k === "a" || k === "a/1");
  assert.deepEqual(shown(rows), ["a", "  a/1", "    a/1/x", "  a/2", "b"]);
  assert.deepEqual(asked, ["a", "a/1"]);
  assert.deepEqual(rows.map((r) => r.parent), [-1, 0, 1, 0, -1], "each row knows its parent's index");
  // A row open inside a closed one stays hidden.
  assert.deepEqual(shown(flattenTree(src, (k) => k === "a/1")), ["a", "b"]);
});

test("a tree model opens and closes rows, keeping them open by key as the data changes", () => {
  const [roots, setRoots] = signal<Node[]>(data);
  const tree = treeModel(source(roots), { open: ["a"] });
  assert.deepEqual(shown(tree.rows()), ["a", "  a/1", "  a/2", "b"]);
  tree.toggle("a/1");
  assert.deepEqual(shown(tree.rows()), ["a", "  a/1", "    a/1/x", "  a/2", "b"]);
  setRoots([n("a", n("a/1", n("a/1/x"), n("a/1/y"))), n("c")]);
  assert.deepEqual(shown(tree.rows()), ["a", "  a/1", "    a/1/x", "    a/1/y", "c"], "the new data, still open");
  tree.setOpen("a", false);
  assert.deepEqual(shown(tree.rows()), ["a", "c"]);
  tree.setOpen("a", true);
  assert.equal(tree.isOpen("a/1"), true, "a row inside stays open while hidden");
  tree.collapseAll();
  assert.deepEqual(shown(tree.rows()), ["a", "c"]);
});

test("children fetched with loadChildren show Loading until they come, once, or say why they didn't", async () => {
  const fetched: string[] = [];
  let fail = false;
  const load = loadChildren<Node>(
    (x) => x.path,
    async (x) => {
      fetched.push(x.path);
      await Promise.resolve();
      if (fail) throw new Error("offline");
      return [n(`${x.path}/child`)];
    },
  );
  const tree = treeModel({ roots: () => [n("a"), n("b")], key: (x) => x.path, hasChildren: () => true, children: load });
  tree.setOpen("a", true);
  assert.deepEqual(shown(tree.rows()), ["a", "  (loading)", "b"]);
  await new Promise((r) => setTimeout(r, 0));
  assert.deepEqual(shown(tree.rows()), ["a", "  a/child", "b"]);
  tree.setOpen("a", false);
  tree.setOpen("a", true);
  assert.deepEqual(fetched, ["a"], "fetched once, then kept");
  fail = true;
  tree.setOpen("b", true);
  await new Promise((r) => setTimeout(r, 0));
  const failed = tree.rows()[3];
  assert.equal(failed?.kind === "failed" && failed.message, "offline");
  // Forgetting fetches again, and an answer to a forgotten fetch is dropped.
  fail = false;
  load.forget("b");
  load.forget("b");
  await new Promise((r) => setTimeout(r, 0));
  assert.deepEqual(shown(tree.rows()).slice(2), ["b", "  b/child"]);
  assert.deepEqual(fetched, ["a", "b", "b", "b"]);
});

test("refreshing a row's children shows the old ones until the new come; forgetting can pick rows", async () => {
  const fetched: string[] = [];
  const load = loadChildren<Node>(
    (x) => x.path,
    async (x) => {
      fetched.push(x.path);
      const at = fetched.length;
      await Promise.resolve();
      return [n(`${x.path}/${at}`)];
    },
  );
  const tree = treeModel({ roots: () => [n("a"), n("b")], key: (x) => x.path, hasChildren: () => true, children: load });
  tree.setOpen("a", true);
  tree.setOpen("b", true);
  tree.rows();
  await new Promise((r) => setTimeout(r, 0));
  assert.deepEqual(shown(tree.rows()), ["a", "  a/1", "b", "  b/2"]);
  const first = load.refresh(n("a"));
  const second = load.refresh(n("a"));
  assert.deepEqual(shown(tree.rows()), ["a", "  a/1", "b", "  b/2"], "no Loading…");
  await Promise.all([first, second]);
  assert.deepEqual(shown(tree.rows()), ["a", "  a/4", "b", "  b/2"], "the last one asked for wins");
  load.forget((k) => k !== "a");
  assert.deepEqual(shown(tree.rows()), ["a", "  a/4", "b", "  (loading)"]);
});

/** Stands in for app-host: records commits and hands back the window's event stream. */
class FakeHost {
  requests: { method: string; params: unknown }[] = [];
  part: (p: unknown) => void = () => {};
  request(_to: string, method: string, params: unknown) {
    this.requests.push({ method, params });
    return Promise.resolve(null);
  }
  stream(_to: string, _method: string, _params: unknown, part: (p: unknown) => void) {
    this.part = part;
    return () => {};
  }
  exit() {}
  ops(): SceneOp[] {
    return this.requests.filter((r) => r.method === "commit").flatMap((r) => (r.params as { ops: SceneOp[] }).ops);
  }
}

const tick = () => new Promise((r) => setTimeout(r, 0));

test("a tree table opens rows from the keyboard and the mouse, and keeps its selection on the same row", async () => {
  const host = new FakeHost();
  (globalThis as { __idealos?: unknown }).__idealos = host;
  const tree = treeModel(source(() => data));
  const chosen: (string | undefined)[] = [];
  const activated: string[] = [];
  const opened = openWindow({ title: "Tree" }, () =>
    treeTable(
      {
        tree,
        rowHeight: 20,
        columns: [{ key: "name", title: "Name", width: 100 }, { key: "size", title: "Size", width: 50 }],
        onSelect: (key) => chosen.push(key),
        onActivate: (x) => activated.push(x.path),
      },
      (x) => [label({ text: () => x()?.path ?? "" }), label({ text: () => String(x()?.kids?.length ?? "") })],
    ),
  );
  host.part({ kind: "opened", window: 3, width: 300, height: 200 });
  await opened;
  await tick();
  const list = host.ops().find((op) => op.op === "create" && op.type === "vlist") as { id: number; props: Record<string, unknown> };
  assert.equal(list.props.tree, true, "the compositor sends Left and Right as expand events");
  const event = (event: string, value: unknown) => host.part({ kind: "event", node: list.id, event, value });
  const sent = () => {
    const sets = host.ops().filter((op) => op.op === "set" && op.id === list.id);
    return sets.map((op) => (op as { props: Record<string, unknown> }).props);
  };
  const last = (key: string) => sent().filter((p) => key in p).at(-1)?.[key];

  event("range", [0, 9]);
  await tick();
  assert.equal(last("count"), 2, "closed rows' children aren't counted");

  // Right on "a" opens it; Right again steps into its first child.
  event("selection", [[0, 0]]);
  event("expand", [0, true]);
  await tick();
  assert.equal(last("count"), 4);
  event("expand", [0, true]);
  await tick();
  assert.deepEqual(last("selected"), [[1, 1]], "on to a/1");
  assert.deepEqual(chosen, ["a", "a/1"]);

  // Enter on a row that opens toggles it; on a leaf it activates it.
  event("activate", 1);
  await tick();
  assert.equal(last("count"), 5, "a/1 opened");
  event("selection", [[2, 2]]);
  event("activate", 2);
  assert.deepEqual(activated, ["a/1/x"]);

  // Left on a leaf goes to its parent; closing a row with the selection inside moves it up.
  event("expand", [2, false]);
  await tick();
  assert.deepEqual(last("selected"), [[1, 1]]);
  event("selection", [[2, 2]]);
  event("expand", [0, false]);
  await tick();
  assert.equal(last("count"), 2);
  assert.deepEqual(last("selected"), [[0, 0]], "the selection went up to a");
  assert.deepEqual(chosen.at(-1), "a");

  // Opening a row above the selection keeps the same row selected, at its new index.
  event("selection", [[1, 1]]);
  tree.setOpen("a", true);
  await tick();
  assert.deepEqual(last("selected"), [[4, 4]], "b moved down past a's rows");
});

test("a selection on a Loading row stays put as the children come in, on the first of them", async () => {
  const host = new FakeHost();
  (globalThis as { __idealos?: unknown }).__idealos = host;
  let answer: (items: Node[]) => void = () => {};
  const tree = treeModel<Node>({
    roots: () => [n("a"), n("b")],
    key: (x) => x.path,
    hasChildren: (x) => x.path === "a",
    children: loadChildren(
      (x) => x.path,
      () => new Promise<Node[]>((done) => (answer = done)),
    ),
  });
  const chosen: (string | undefined)[] = [];
  const opened = openWindow({ title: "Lazy" }, () =>
    treeTable(
      { tree, rowHeight: 20, columns: [{ key: "name", title: "Name", width: 100 }], onSelect: (key) => chosen.push(key) },
      (x) => [label({ text: () => x()?.path ?? "" })],
    ),
  );
  host.part({ kind: "opened", window: 3, width: 300, height: 200 });
  await opened;
  await tick();
  const list = host.ops().find((op) => op.op === "create" && op.type === "vlist") as { id: number };
  const event = (event: string, value: unknown) => host.part({ kind: "event", node: list.id, event, value });
  /** The selections sent to the compositor since op `from`. */
  const sentSince = (from: number) =>
    host
      .ops()
      .slice(from)
      .flatMap((op) => (op.op === "set" && op.id === list.id && "selected" in op.props ? [op.props.selected] : []));
  event("range", [0, 9]);
  tree.setOpen("a", true);
  event("selection", [[1, 1]]); // Down, onto "Loading…"
  await tick();
  const before = host.ops().length;
  answer([n("a/1"), n("a/2")]);
  await tick();
  await tick();
  assert.deepEqual(tree.rows().map((r) => r.key), ["a", "a/1", "a/2", "b"]);
  assert.deepEqual(sentSince(before), [], "the selection isn't taken away: row 1 stays selected, a/1 now");
  assert.equal(chosen.at(-1), "a/1", "and the app hears it's a/1");
  // It's on a/1 now: Left goes to its parent, a.
  event("expand", [1, false]);
  await tick();
  assert.deepEqual(sentSince(before), [[[0, 0]]]);
  assert.equal(chosen.at(-1), "a");
});
