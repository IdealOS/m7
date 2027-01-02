// The SDK against a fake app-host: signals, live queries and windows, checked by
// the requests the SDK sends and the stream parts it's given.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { applyWatch } from "../src/db.ts";
import { helpCommand, helpLink, helpTarget } from "../src/help.ts";
import { frames, here, originOf } from "../src/debug.ts";
import type { Doc, PrintJob, SceneOp } from "../src/protocol.ts";
import {
  batch,
  button,
  buttonGroup,
  colorPicker,
  cssToHex,
  details,
  dialog,
  checkbox,
  clipboard,
  db,
  canvasEach,
  each,
  eachInRow,
  effect,
  graph,
  group,
  html,
  HTML_API,
  hstack,
  type KeyEvent,
  label,
  listControl,
  listStatus,
  memo,
  menu,
  openWindow,
  opens,
  pdf,
  printing,
  video,
  permissions,
  pty,
  rect,
  sound,
  root,
  surface,
  web,
  setClipboard,
  scroll,
  scrollControl,
  signal,
  textArea,
  textControl,
  findAction,
  textField,
  virtualList,
  windowsKept,
  table,
  toRanges,
  fromRanges,
  nextSort,
  vstack,
  remote,
  spelling,
  wakeups,
  widgetHost,
  nextBoundary,
} from "../src/index.ts";

type Stream = { to: string; method: string; params: unknown; part: (p: unknown) => void; end: (e?: Error) => void; cancelled: boolean };

/** Stands in for app-host's `__moxon`. */
class FakeHost {
  requests: { to: string; method: string; params: unknown; options?: { timeoutMs?: number } }[] = [];
  streams: Stream[] = [];
  answer: (to: string, method: string, params: unknown) => unknown = () => null;

  request(to: string, method: string, params: unknown, options?: { timeoutMs?: number }) {
    this.requests.push(options ? { to, method, params, options } : { to, method, params });
    return Promise.resolve(this.answer(to, method, params));
  }
  stream(to: string, method: string, params: unknown, part: (p: unknown) => void, end: (e?: Error) => void) {
    const s: Stream = { to, method, params, part, end, cancelled: false };
    this.streams.push(s);
    return () => {
      s.cancelled = true;
    };
  }
  exit() {}
  /** The ops of every commit so far, in order. */
  commits(): SceneOp[][] {
    return this.requests.filter((r) => r.method === "commit").map((r) => (r.params as { ops: SceneOp[] }).ops);
  }
}

function fresh(): FakeHost {
  const host = new FakeHost();
  (globalThis as { __moxon?: unknown }).__moxon = host;
  return host;
}

const tick = () => new Promise((r) => setTimeout(r, 0));

const doc = (id: string, data: Record<string, unknown> = {}): Doc => ({ id, type: "Note", created: 1, updated: 1, data });

test("effects re-run when what they read changes, and track dependencies afresh", () => {
  const [a, setA] = signal(1);
  const [b, setB] = signal(10);
  const [useA, setUseA] = signal(true);
  const seen: number[] = [];
  effect(() => seen.push(useA() ? a() : b()));
  setA(2);
  setB(20); // not read yet: no run
  setUseA(false);
  setA(3); // no longer read: no run
  setB(30);
  assert.deepEqual(seen, [1, 2, 20, 30]);
  setB(30); // same value: no run
  assert.equal(seen.length, 4);
});

test("batch folds writes into one run, and memo follows its inputs", () => {
  const [x, setX] = signal(1);
  const [y, setY] = signal(2);
  const sum = memo(() => x() + y());
  const runs: number[] = [];
  effect(() => runs.push(sum()));
  batch(() => {
    setX(5);
    setY(6);
  });
  assert.deepEqual(runs, [3, 11]);
});

test("disposing a root stops its effects", () => {
  const [n, setN] = signal(0);
  const seen: number[] = [];
  const dispose = root((d) => {
    effect(() => seen.push(n()));
    return d;
  });
  setN(1);
  dispose();
  setN(2);
  assert.deepEqual(seen, [0, 1]);
});

test("watch parts are applied in the documented way", () => {
  let list = applyWatch([], { kind: "initial", docs: [doc("a"), doc("b"), doc("c")] });
  list = applyWatch(list, {
    kind: "diff",
    added: [doc("d")],
    changed: [doc("b", { v: 2 })],
    removed: ["a"],
    order: ["d", "c", "b"],
  });
  assert.deepEqual(list.map((d) => d.id), ["d", "c", "b"]);
  assert.deepEqual(list[2].data, { v: 2 });
  list = applyWatch(list, { kind: "diff", added: [], changed: [], removed: ["c"] });
  assert.deepEqual(list.map((d) => d.id), ["d", "b"]);
});

test("a live query follows its watch stream", () => {
  const host = fresh();
  const notes = db.live({ type: "Note" });
  const seen: string[][] = [];
  effect(() => seen.push(notes().map((d) => d.id)));
  const s = host.streams[0];
  assert.deepEqual([s.to, s.method, s.params], ["db", "watch", { type: "Note" }]);
  assert.equal(notes.ready(), false);
  s.part({ kind: "initial", docs: [doc("a")] });
  s.part({ kind: "diff", added: [doc("b")], changed: [], removed: [], order: ["a", "b"] });
  assert.equal(notes.ready(), true);
  assert.deepEqual(seen, [[], ["a"], ["a", "b"]]);
  notes.close();
  assert.ok(s.cancelled);
});

test("a live query sent in parts changes once, when the last part arrives", () => {
  const host = fresh();
  const notes = db.live({ type: "Note" });
  const seen: string[][] = [];
  effect(() => seen.push(notes().map((d) => d.id)));
  const s = host.streams[0];
  s.part({ kind: "initial", docs: [doc("a")], more: true });
  s.part({ kind: "diff", added: [doc("b")], changed: [], removed: [], more: true });
  assert.equal(notes.ready(), false, "not ready while more is to come");
  s.part({ kind: "diff", added: [doc("c")], changed: [], removed: [] });
  assert.equal(notes.ready(), true);
  // A later change in parts: dropped first, sorted last.
  s.part({ kind: "diff", added: [doc("d")], changed: [], removed: ["a"], more: true });
  s.part({ kind: "diff", added: [doc("e")], changed: [doc("b", { v: 2 })], removed: [], order: ["e", "d", "c", "b"] });
  assert.deepEqual(seen, [[], ["a", "b", "c"], ["e", "d", "c", "b"]]);
  assert.deepEqual(notes()[3].data, { v: 2 });
  notes.close();
});

test("a live query is loading until its first result, or an error, arrives", () => {
  const host = fresh();
  const notes = db.live({ type: "Note" });
  assert.equal(notes.loading(), true);
  host.streams[0].part({ kind: "initial", docs: [] });
  assert.equal(notes.loading(), false);
  const broken = db.live({ type: "Note" });
  host.streams[1].end(new Error("too big"));
  assert.equal(broken.loading(), false, "an error isn't loading forever");
  assert.equal(broken.ready(), false);
});

test("a list's status says Loading… until its query arrives, then why it's empty", async () => {
  const host = fresh();
  const notes = db.live({ type: "Note" });
  const opened = openWindow({ title: "Notes" }, () =>
    vstack({}, listStatus({ loading: notes.loading, empty: () => (notes().length === 0 ? "No notes yet." : "") })),
  );
  const s = host.streams[1];
  s.part({ kind: "opened", window: 4, width: 300, height: 240 });
  await opened;
  await tick();
  const sets = () => host.commits().flat().filter((op) => op.op === "set") as { props: Record<string, unknown> }[];
  const last = (key: string) => sets().filter((op) => key in op.props).at(-1)?.props[key];
  assert.equal(last("text"), "Loading…");
  assert.equal(last("hidden") ?? false, false);
  host.streams[0].part({ kind: "initial", docs: [] });
  await tick();
  assert.equal(last("text"), "No notes yet.");
  host.streams[0].part({ kind: "diff", added: [doc("a")], changed: [], removed: [] });
  await tick();
  assert.equal(last("hidden"), true, "hidden while the list has rows");
});

test("clicks and tracks say what the modifiers held ask, by name", async () => {
  const host = fresh();
  const heard: unknown[] = [];
  void openWindow({ title: "Dial" }, () =>
    button({ onClick: (e) => void heard.push(e), onTrack: (e) => void heard.push(e) }));
  const s = host.streams[0];
  s.part({ kind: "opened", window: 4, width: 300, height: 240 });
  await tick();
  const listen = host.commits()[0].find((op) => op.op === "listen") as { id: number };
  s.part({ kind: "event", node: listen.id, event: "click" });
  s.part({ kind: "event", node: listen.id, event: "click", value: { mod: true, duplicate: true } });
  const at = { phase: "move", x: 1, y: 2, w: 3, h: 4 };
  s.part({ kind: "event", node: listen.id, event: "track", value: { ...at, constrain: true, add_to_selection: true } });
  const none = { constrain: false, add_to_selection: false, duplicate: false };
  assert.deepEqual(heard, [
    { mod: false, ...none },
    { mod: true, ...none, duplicate: true },
    { ...at, constrain: true, add_to_selection: true, duplicate: false },
  ]);
});

test("a window sends one commit at a time: changes made while one is unanswered go together when it is answered", async () => {
  const host = fresh();
  // Commits are answered when the test says so.
  const unanswered: ((r: null) => void)[] = [];
  host.answer = (_to, method) => (method === "commit" ? new Promise<null>((r) => unanswered.push(r)) : null);
  const [n, setN] = signal(0);
  const opened = openWindow({ title: "Fast" }, () => label({ text: () => `n ${n()}` }));
  host.streams[0].part({ kind: "opened", window: 7, width: 300, height: 200 });
  await opened;
  await tick();
  assert.equal(host.commits().length, 1, "the build");
  const texts = (ops: SceneOp[]) => ops.map((op) => (op.op === "set" ? op.props.text : undefined));

  // As fast as it likes, the app sends nothing more until that's answered.
  for (let i = 1; i <= 5; i++) {
    setN(i);
    await tick();
  }
  assert.equal(host.commits().length, 1);
  unanswered.shift()!(null);
  await tick();
  assert.equal(host.commits().length, 2);
  assert.deepEqual(texts(host.commits()[1]), ["n 1", "n 2", "n 3", "n 4", "n 5"], "in the order they were made");

  // And the next waits for that one in turn.
  setN(6);
  await tick();
  assert.equal(host.commits().length, 2);
  unanswered.shift()!(null);
  await tick();
  assert.deepEqual(texts(host.commits()[2]), ["n 6"]);

  // With nothing unanswered, a change goes at the end of its turn, as ever.
  unanswered.shift()!(null);
  await tick();
  setN(7);
  await tick();
  assert.deepEqual(texts(host.commits()[3]), ["n 7"]);
});

test("a commit that fails doesn't hold back the ones after it", async () => {
  const host = fresh();
  const failing: ((e: Error) => void)[] = [];
  host.answer = (_to, method) => (method === "commit" ? new Promise<null>((_, reject) => failing.push(reject)) : null);
  const [n, setN] = signal(0);
  const opened = openWindow({ title: "Fails" }, () => label({ text: () => `n ${n()}` }));
  host.streams[0].part({ kind: "opened", window: 8, width: 300, height: 200 });
  await opened;
  await tick();
  setN(1);
  await tick();
  assert.equal(host.commits().length, 1);
  const logged = console.error;
  console.error = () => {};
  try {
    failing.shift()!(new Error("the service didn't answer in time"));
    await tick();
  } finally {
    console.error = logged;
  }
  assert.equal(host.commits().length, 2);
});

test("an export is asked for after the changes made before it, even with a commit unanswered", async () => {
  const host = fresh();
  host.answer = (_to, method) => (method === "commit" ? new Promise<null>(() => {}) : null);
  const [n, setN] = signal(0);
  let shown: ReturnType<typeof label> | undefined;
  const opened = openWindow({ title: "Export" }, () => (shown = label({ text: () => `n ${n()}` })));
  host.streams[0].part({ kind: "opened", window: 9, width: 300, height: 200 });
  const win = await opened;
  await tick();
  setN(1);
  void win.exportCanvas(shown!, { format: "svg" });
  const sent = host.requests.filter((r) => r.to === "compositor").map((r) => r.method);
  assert.deepEqual(sent, ["commit", "commit", "export_canvas"]);
  const sheets = [{ w: 816, h: 1056, places: [{ page: 0, x: 72, y: 48 }, { page: 0, x: 408, y: 48, turn: 2 }] }];
  void win.exportCanvas(shown!, { format: "pdf", sheets });
  assert.deepEqual((host.requests.at(-1)!.params as { sheets?: unknown }).sheets, sheets);
  assert.deepEqual(host.commits()[1].map((op) => (op.op === "set" ? op.props.text : undefined)), ["n 1"]);
});

test("a window is built once, committed per microtask, and clicks reach handlers", async () => {
  const host = fresh();
  const opened = openWindow({ title: "Counter", width: 300 }, () => {
    const [count, setCount] = signal(0);
    return vstack(
      { padding: 16, gap: 12 },
      label({ text: () => `Count: ${count()}`, size: 20 }),
      button({ label: "Add one", onClick: (e) => setCount((n) => n + (e.mod ? 10 : 1)) }),
    );
  });
  const s = host.streams[0];
  assert.deepEqual([s.to, s.method, s.params], ["compositor", "open_window", { title: "Counter", width: 300, height: undefined }]);
  s.part({ kind: "opened", window: 4, width: 300, height: 240 });
  const win = await opened;
  assert.equal(win.id, 4);
  await tick();

  const [first] = host.commits();
  assert.equal(host.commits().length, 1, "the whole build is one commit");
  const creates = first.filter((op) => op.op === "create");
  assert.deepEqual(creates.map((op) => op.op === "create" && op.type), ["label", "button", "vstack"]);
  const labelId = (creates[0] as { id: number }).id;
  const buttonId = (creates[1] as { id: number }).id;
  const stackId = (creates[2] as { id: number }).id;
  assert.ok(first.some((op) => op.op === "set" && op.id === labelId && op.props.text === "Count: 0"));
  assert.ok(first.some((op) => op.op === "listen" && op.id === buttonId));
  assert.ok(first.some((op) => op.op === "insert" && op.parent === 1 && op.child === stackId));
  assert.ok(first.every((op) => !("id" in op) || (op as { id: number }).id > 1), "ids above the content area");

  // Two clicks before the microtask runs are one commit with the latest text.
  s.part({ kind: "event", node: buttonId, event: "click" });
  s.part({ kind: "event", node: buttonId, event: "click" });
  await tick();
  const second = host.commits()[1];
  assert.deepEqual(second.at(-1), { op: "set", id: labelId, props: { text: "Count: 2" } });

  // A click with Mod held says so.
  s.part({ kind: "event", node: buttonId, event: "click", value: { mod: true } });
  await tick();
  assert.deepEqual(host.commits()[2].at(-1), { op: "set", id: labelId, props: { text: "Count: 12" } });

  // The close button closes the window: the request is cancelled.
  s.part({ kind: "close" });
  assert.ok(s.cancelled);
  await win.closed;
});

test("onClose can hold on to the window or refuse, and says so", async () => {
  const host = fresh();
  let answer: boolean | "refuse" | undefined = false;
  const opened = openWindow({ title: "Draft", onClose: () => answer }, () => label({ text: "hi" }));
  const s = host.streams[0];
  s.part({ kind: "opened", window: 3, width: 100, height: 100 });
  const win = await opened;
  const answers = () => host.requests.filter((r) => r.method === "answer_close").map((r) => r.params);
  s.part({ kind: "close" });
  assert.deepEqual(answers(), [{ window: 3, answer: "holding" }]);
  answer = "refuse";
  s.part({ kind: "close", quit: true });
  assert.deepEqual(answers()[1], { window: 3, answer: "refuse" });
  assert.ok(!s.cancelled);
  answer = undefined;
  s.part({ kind: "close" });
  assert.ok(s.cancelled, "closing it is the answer");
  assert.equal(answers().length, 2);
  await win.closed;
});

test("a window's app menu items follow a signal, and choosing one calls onMenu", async () => {
  const host = fresh();
  const [items, setItems] = signal(["New"]);
  const chosen: string[] = [];
  const opened = openWindow({ title: "Menus", menu: items, onMenu: (item) => chosen.push(item) }, () => label({ text: "hi" }));
  host.streams[0].part({ kind: "opened", window: 2, width: 100, height: 100 });
  await opened;
  await tick();
  assert.ok(host.commits()[0].some((op) => op.op === "set" && op.id === 1 && JSON.stringify(op.props.app_menu) === '["New"]'));
  setItems(["New", "Export"]);
  await tick();
  assert.deepEqual(host.commits()[1], [{ op: "set", id: 1, props: { app_menu: ["New", "Export"] } }]);
  host.streams[0].part({ kind: "event", node: 1, event: "menu", value: "Export" });
  assert.deepEqual(chosen, ["Export"]);
});

test("a window's title may follow a signal", async () => {
  const host = fresh();
  const [game, setGame] = signal("Klondike");
  const opened = openWindow({ title: () => `Cards - ${game()}` }, () => label({ text: "hi" }));
  assert.equal((host.streams[0].params as { title: string }).title, "Cards - Klondike");
  host.streams[0].part({ kind: "opened", window: 2, width: 100, height: 100 });
  await opened;
  await tick();
  assert.ok(!host.commits()[0].some((op) => op.op === "set" && op.id === 1), "it opened with that title");
  setGame("FreeCell");
  await tick();
  assert.deepEqual(host.commits()[1], [{ op: "set", id: 1, props: { title: "Cards - FreeCell" } }]);
  setGame("FreeCell");
  await tick();
  assert.equal(host.commits().length, 2);
});

test("what a window keeps follows signals, and comes back after a restart", async () => {
  const host = fresh();
  const [doc, setDoc] = signal<string | undefined>(undefined);
  const opened = openWindow({ title: "Reader", keep: () => (doc() ? { doc: doc() } : undefined) }, () => label({ text: "hi" }));
  host.streams[0].part({ kind: "opened", window: 2, width: 100, height: 100 });
  await opened;
  const kept = () => host.requests.filter((r) => r.method === "keep_window").map((r) => r.params);
  await tick();
  assert.deepEqual(kept(), [], "nothing to keep");
  setDoc("a");
  await tick();
  setDoc(undefined);
  await tick();
  assert.deepEqual(kept(), [{ window: 2, state: '{"doc":"a"}' }, { window: 2, state: null }]);

  host.answer = (to, method) => (to === "session" && method === "kept" ? { windows: ['{"doc":"a"}', null] } : null);
  assert.deepEqual(await windowsKept(), [{ doc: "a" }, undefined]);
  host.answer = () => {
    throw new Error("no such method");
  };
  assert.deepEqual(await windowsKept(), [], "an older system: afresh");
});

test("a window's actions follow signals, and run when asked for while enabled", async () => {
  const host = fresh();
  const [on, setOn] = signal(false);
  const ran: string[] = [];
  const opened = openWindow(
    {
      title: "Actions",
      actions: () => [
        { id: "new-document", label: "New Note", run: () => ran.push("new") },
        { id: "print", enabled: on(), run: () => ran.push("print") },
      ],
      menu: [{ action: "new-document" }, "Help"],
    },
    () => dialog({ actions: [{ id: "print", run: () => ran.push("dialog") }] }),
  );
  const s = host.streams[0];
  s.part({ kind: "opened", window: 2, width: 100, height: 100 });
  await opened;
  await tick();
  const sets = host.commits()[0].flatMap((op) => (op.op === "set" ? [op] : []));
  const declared = (enabled: boolean) => [{ id: "new-document", label: "New Note" }, { id: "print", enabled }];
  assert.deepEqual(sets.find((op) => op.id === 1 && "actions" in op.props)?.props, { actions: declared(false) });
  assert.deepEqual(sets.find((op) => op.id === 1 && "app_menu" in op.props)?.props, { app_menu: [{ action: "new-document" }, "Help"] });
  const shown = sets.find((op) => op.id !== 1 && "actions" in op.props);
  assert.deepEqual(shown?.props, { actions: [{ id: "print" }] });
  const ask = (node: number, id: string) => s.part({ kind: "event", node, event: "action", value: { id } });
  ask(1, "new-document");
  ask(1, "print");
  ask(1, "save");
  ask(shown!.id, "print");
  assert.deepEqual(ran, ["new", "dialog"], "print is off, and nothing saves");
  setOn(true);
  await tick();
  assert.deepEqual(host.commits()[1], [{ op: "set", id: 1, props: { actions: declared(true) } }]);
  ask(1, "print");
  assert.deepEqual(ran, ["new", "dialog", "print"]);
});

test("a held action begins and always ends, once each", async () => {
  const host = fresh();
  const [on, setOn] = signal(true);
  const [open, setOpen] = signal(true);
  const heard: string[] = [];
  const hold = (what: string) => (held: boolean) => heard.push(`${what} ${held}`);
  const opened = openWindow({ title: "Held", actions: () => (on() ? [{ id: "x.pan", label: "Pan", hold: hold("pan") }] : []) }, () =>
    vstack({}, each(() => (open() ? ["only"] : []), (k) => k, () => dialog({ actions: [{ id: "x.peek", hold: hold("peek") }] }))),
  );
  const s = host.streams[0];
  s.part({ kind: "opened", window: 2, width: 100, height: 100 });
  await opened;
  await tick();
  const sets = host.commits()[0].flatMap((op) => (op.op === "set" && "actions" in op.props ? [op] : []));
  assert.deepEqual(sets.find((op) => op.id === 1)?.props, { actions: [{ id: "x.pan", label: "Pan", held: true }] });
  const ask = (node: number, id: string, phase: string) => s.part({ kind: "event", node, event: "action", value: { id, phase } });
  ask(1, "x.pan", "begin");
  ask(1, "x.pan", "begin");
  ask(1, "x.pan", "end");
  ask(1, "x.pan", "end");
  assert.deepEqual(heard.splice(0), ["pan true", "pan false"]);
  ask(1, "x.pan", "begin");
  setOn(false);
  await tick();
  ask(1, "x.pan", "end");
  assert.deepEqual(heard.splice(0), ["pan true", "pan false"], "though it's gone by then");
  ask(1, "x.pan", "begin");
  assert.deepEqual(heard, [], "and not begun");
  const peek = sets.find((op) => op.id !== 1)!;
  ask(peek.id, "x.peek", "begin");
  setOpen(false);
  await tick();
  assert.deepEqual(heard, ["peek true", "peek false"], "its dialog went");
});

test("a window opens despite mistakes in its style, and each is logged as a warning", async () => {
  const host = fresh();
  const warnings: string[] = [];
  const warn = console.warn;
  console.warn = (...args: unknown[]) => warnings.push(args.join(" "));
  try {
    const opened = openWindow({ title: "Styled", style: "button { colour: #fff; color: #000 }" }, () => label({ text: "hi" }));
    const s = host.streams[0];
    s.part({
      kind: "opened",
      window: 5,
      width: 100,
      height: 100,
      style_errors: [{ line: 1, col: 10, message: 'no property "colour"' }],
    });
    assert.equal((await opened).id, 5);
    assert.deepEqual(warnings, ['style: left out line 1, column 10: no property "colour"']);
  } finally {
    console.warn = warn;
  }
});

/** A node's props without where it was made (see the debug_src test). */
function withoutSrc(props: Record<string, unknown> | undefined): Record<string, unknown> {
  const { debug_src: _, ...rest } = props ?? {};
  return rest;
}

test("a graph sends its values, and new ones as a signal changes", async () => {
  const host = fresh();
  const [values, setValues] = signal<number[]>([0.25]);
  const opened = openWindow({ title: "Graph" }, () => graph({ values, count: 60, color: "$accent", h: 40 }));
  host.streams[0].part({ kind: "opened", window: 1, width: 300, height: 200 });
  await opened;
  await tick();
  const create = host.commits()[0].find((op) => op.op === "create") as { id: number; type: string; props: Record<string, unknown> };
  assert.equal(create.type, "graph");
  assert.deepEqual(withoutSrc(create.props), { count: 60, color: "$accent", h: 40 }, "fixed props go with the create");
  assert.ok(host.commits()[0].some((op) => op.op === "set" && op.id === create.id && JSON.stringify(op.props.values) === "[0.25]"));
  setValues((v) => [...v, 1]);
  await tick();
  assert.deepEqual(host.commits()[1], [{ op: "set", id: create.id, props: { values: [0.25, 1] } }]);
});

test("an html page sends its tree and hears the links followed in it", async () => {
  const host = fresh();
  const followed: unknown[] = [];
  const doc = { version: 1, nodes: [] };
  const opened = openWindow({ title: "Page" }, () => html({ doc, onLink: (l) => followed.push(l) }));
  host.streams[0].part({ kind: "opened", window: 1, width: 300, height: 200 });
  await opened;
  await tick();
  const create = host.commits()[0].find((op) => op.op === "create") as { id: number; type: string; props: Record<string, unknown> };
  assert.equal(create.type, "html");
  assert.deepEqual(withoutSrc(create.props), { doc, api: HTML_API }, "with the API version it's written for");
  host.streams[0].part({ kind: "event", node: create.id, event: "link", value: { href: "https://example.com", index: 0 } });
  assert.deepEqual(followed, [{ href: "https://example.com", index: 0 }]);
});

test("an html page with onSelect asks for selection events and hears them", async () => {
  const host = fresh();
  const told: unknown[] = [];
  const doc = { version: 1, nodes: [] };
  const opened = openWindow({ title: "Page" }, () => html({ doc, onSelect: (s) => told.push(s) }));
  host.streams[0].part({ kind: "opened", window: 1, width: 300, height: 200 });
  await opened;
  await tick();
  const create = host.commits()[0].find((op) => op.op === "create") as { id: number; props: Record<string, unknown> };
  assert.deepEqual(withoutSrc(create.props), { doc, api: HTML_API, selectEvents: true });
  host.streams[0].part({ kind: "event", node: create.id, event: "select", value: { text: "Hello" } });
  host.streams[0].part({ kind: "event", node: create.id, event: "select", value: null });
  assert.deepEqual(told, [{ text: "Hello" }, null]);
});

test("an html page's hosts and forms are the app's widgets, and a form sends its values", async () => {
  const host = fresh();
  const sent: unknown[] = [];
  const commands: unknown[] = [];
  const doc = {
    version: 1,
    nodes: [],
    forms: [{ node: 1, action: "--review", hidden: [["app", "weather"]] }],
    controls: [
      { node: 2, form: 1, kind: "radio", name: "stars", value: "4" },
      { node: 3, form: 1, kind: "radio", name: "stars", value: "5", checked: true },
      { node: 4, form: 1, kind: "text", name: "title", placeholder: "Sum it up" },
      { node: 5, form: 1, kind: "checkbox", name: "recommend" },
      { node: 6, form: 1, kind: "select", name: "version", options: [{ value: "96", label: "96.2", selected: false }, { value: "97", label: "97.0", selected: true }] },
      { node: 7, form: 1, kind: "submit" },
    ],
  };
  const opened = openWindow({ title: "Store" }, () =>
    html({
      doc,
      firstParty: true,
      hosts: { install: button({ label: "Install" }) },
      onSubmit: (f) => sent.push(f),
      onCommand: (c) => commands.push(c),
    }),
  );
  host.streams[0].part({ kind: "opened", window: 1, width: 300, height: 200 });
  await opened;
  await tick();
  const ops = host.commits().flat() as { op: string; id?: number; type?: string; props?: Record<string, unknown>; parent?: number; child?: number }[];
  const created = ops.filter((o) => o.op === "create");
  const page = created.find((o) => o.type === "html")!;
  assert.ok(!("hosts" in page.props!) && !("onSubmit" in page.props!), "both stay in the app");
  const hostsOf = created.filter((o) => o.type === "hstack" && ops.some((i) => i.op === "insert" && i.parent === page.id && i.child === o.id));
  assert.deepEqual(hostsOf.map((o) => o.props!.host), ["install", "radio", "radio", "text", "checkbox", "select"]);
  const field = created.find((o) => o.type === "text_field")!;
  assert.equal(field.props!.placeholder, "Sum it up");
  const select = created.find((o) => o.type === "select")!;
  assert.equal(select.props!.value, "97.0", "the option the markup chose");

  // The user types a title, turns the box on, picks the first radio and the other version.
  const [radio4] = created.filter((o) => o.type === "checkbox" && created.indexOf(o) < created.indexOf(field));
  const box = created.filter((o) => o.type === "checkbox").at(-1)!;
  const event = (node: number, event: string, value: unknown) => host.streams[0].part({ kind: "event", node, event, value });
  event(field.id!, "change", "Sunny");
  event(box.id!, "change", true);
  event(radio4.id!, "change", true);
  event(select.id!, "change", "96.2");
  event(page.id!, "command", { command: "--review" });
  assert.deepEqual(sent, [
    { action: "--review", values: [["app", "weather"], ["stars", "4"], ["title", "Sunny"], ["recommend", "on"], ["version", "96"]] },
  ]);
  // Another command is the app's, as before.
  event(page.id!, "command", { command: "--share" });
  assert.deepEqual(commands, [{ command: "--share" }]);
});

test("a web page's forms are widgets that follow the page, and say where a form would go", async () => {
  const host = fresh();
  const sent: unknown[] = [];
  const search = {
    forms: [{ node: 1, action: "https://shop.example/search", hidden: [["lang", "en"]] }, { node: 9, action: "https://shop.example/note", method: "post" }],
    controls: [
      { node: 2, form: 1, kind: "search", name: "q", placeholder: "Search" },
      { node: 3, form: 1, kind: "checkbox", name: "new", value: "1", checked: true },
      { node: 4, form: 1, kind: "button", name: "go", value: "find", placeholder: "Find it" },
      { node: 5, form: 1, kind: "button", name: "go", value: "lucky", placeholder: "Lucky" },
      { node: 10, form: 9, kind: "text_area", name: "note" },
      { node: 11, form: 9, kind: "button", placeholder: "Send" },
    ],
  };
  const [forms, setForms] = signal<unknown>(null);
  const opened = openWindow({ title: "Web" }, () => html({ doc: null, webPage: true, forms, onSubmit: (f) => sent.push(f) }));
  host.streams[0].part({ kind: "opened", window: 1, width: 300, height: 200 });
  await opened;
  await tick();
  type Op = { op: string; id?: number; type?: string; props?: Record<string, unknown>; parent?: number; child?: number };
  const ops = () => host.commits().flat() as Op[];
  const page = ops().find((o) => o.op === "create" && o.type === "html")!;
  assert.ok(!("forms" in page.props!) && !("onSubmit" in page.props!), "both stay in the app");
  const hosts = () => {
    const all = ops();
    const gone = new Set(all.filter((o) => o.op === "destroy").map((o) => o.id));
    return all.filter((o) => o.op === "create" && o.type === "hstack" && !gone.has(o.id) && all.some((i) => i.op === "insert" && i.parent === page.id && i.child === o.id));
  };
  assert.deepEqual(hosts(), [], "a page with no forms has no widgets");

  setForms(search);
  await tick();
  assert.deepEqual(hosts().map((o) => o.props!.host), ["search", "checkbox", "submit", "submit", "textarea", "submit"]);
  const made = (type: string) => ops().filter((o) => o.op === "create" && o.type === type);
  const event = (node: number, event: string, value?: unknown) => host.streams[0].part({ kind: "event", node, event, value });
  const [find, lucky, note] = made("button");
  assert.deepEqual([find, lucky, note].map((b) => b.props!.label), ["Find it", "Lucky", "Send"]);
  const field = made("text_field")[0];
  event(field.id!, "change", "tide tables");
  // Return in the field: the form's first button goes with it, as in a browser.
  event(field.id!, "submit", "tide tables");
  // The other button: only it is sent.
  event(lucky.id!, "click", {});
  event(made("text_area")[0].id!, "change", "Hello");
  event(note.id!, "click", {});
  assert.deepEqual(sent, [
    { action: "https://shop.example/search", method: "get", values: [["lang", "en"], ["q", "tide tables"], ["new", "1"], ["go", "find"]] },
    { action: "https://shop.example/search", method: "get", values: [["lang", "en"], ["q", "tide tables"], ["new", "1"], ["go", "lucky"]] },
    { action: "https://shop.example/note", method: "post", values: [["note", "Hello"]] },
  ]);

  // Another page: its widgets replace these.
  setForms({ forms: [{ node: 1, action: "https://b.example/" }], controls: [{ node: 2, form: 1, kind: "text", name: "name" }] });
  await tick();
  assert.deepEqual(hosts().map((o) => o.props!.host), ["text"]);
  setForms(null);
  await tick();
  assert.deepEqual(hosts(), []);
});

test("each keeps rows in step with a list: added, kept, reordered, removed", async () => {
  const host = fresh();
  const [items, setItems] = signal([{ id: "a", t: "A" }, { id: "b", t: "B" }]);
  const opened = openWindow({ title: "List" }, () =>
    each(items, (i) => i.id, (item) => label({ text: () => item().t })),
  );
  host.streams[0].part({ kind: "opened", window: 1, width: 360, height: 240 });
  await opened;
  await tick();
  const ops = () => host.commits().flat();
  const created = (text: string) =>
    ops().find((op) => op.op === "set" && op.props.text === text) as { id: number } | undefined;
  const aId = created("A")!.id;
  const bId = created("B")!.id;

  host.requests.length = 0;
  setItems([{ id: "b", t: "B2" }, { id: "c", t: "C" }]);
  await tick();
  const update = ops();
  assert.ok(update.some((op) => op.op === "destroy" && op.id === aId), "a's row is destroyed");
  assert.ok(update.some((op) => op.op === "set" && op.id === bId && op.props.text === "B2"), "b's row is kept and updated");
  assert.ok(update.some((op) => op.op === "create" && op.type === "label"), "c gets a new row");
  const inserts = update.filter((op) => op.op === "insert").map((op) => op.op === "insert" && op.index);
  assert.deepEqual(inserts, [1], "only c is put in: b is where it was");

  // The same keys in the same order: only the changed text goes out.
  host.requests.length = 0;
  setItems([{ id: "b", t: "B3" }, { id: "c", t: "C" }]);
  await tick();
  assert.deepEqual(ops(), [{ op: "set", id: bId, props: { text: "B3" } }]);
});

test("each puts in only what's new, unless rows change places", async () => {
  const host = fresh();
  const [items, setItems] = signal([..."abcdef"]);
  const opened = openWindow({ title: "List" }, () => canvasEach(items, (i) => i, (item) => label({ text: item })));
  host.streams[0].part({ kind: "opened", window: 1, width: 360, height: 240 });
  await opened;
  await tick();
  const list = host.commits().flat().find((op) => op.op === "create" && op.type === "canvas") as { id: number };
  // What the compositor would have after these ops.
  const texts = new Map<number, unknown>();
  let shown: number[] = [];
  const follow = () => {
    let inserts = 0;
    for (const op of host.commits().flat()) {
      if (op.op === "set" && "text" in op.props) texts.set(op.id, op.props.text);
      if (op.op === "destroy") shown = shown.filter((id) => id !== op.id);
      if (op.op === "insert" && op.parent === list.id) {
        inserts++;
        shown = shown.filter((id) => id !== op.child);
        shown.splice(op.index, 0, op.child);
      }
    }
    host.requests.length = 0;
    return inserts;
  };
  follow();
  const to = async (next: string) => {
    setItems([...next]);
    await tick();
    const inserts = follow();
    assert.equal(shown.map((id) => texts.get(id)).join(""), next);
    return inserts;
  };
  assert.equal(await to("cdefgh"), 2, "scrolled on: two gone from the front, two new at the end");
  assert.equal(await to("cxdefyh"), 2, "two new in the middle, and one gone");
  assert.equal(await to("cdeh"), 0, "only gone");
  assert.equal(await to("hcde"), 4, "one moved: all put in again");
  let seed = 7;
  const random = (n: number) => (seed = (seed * 48271) % 2147483647) % n;
  for (let i = 0; i < 200; i++) {
    const some = [..."abcdefghijkl"].filter(() => random(3) > 0);
    if (random(3) === 0) some.push(...some.splice(random(some.length + 1), 1 + random(2)));
    await to(some.join(""));
  }
});

test("a new node's reactive props go together, after it's made", async () => {
  const host = fresh();
  const [x, setX] = signal(1);
  const opened = openWindow({ title: "Node" }, () => label({ x, text: () => `at ${x()}`, size: 12 }));
  host.streams[0].part({ kind: "opened", window: 1, width: 360, height: 240 });
  await opened;
  await tick();
  const made = host.commits().flat().find((op) => op.op === "create" && op.type === "label") as { id: number; props: Record<string, unknown> };
  const sets = () => host.commits().flat().flatMap((op) => (op.op === "set" && op.id === made.id ? [op.props] : []));
  assert.equal(made.props.size, 12);
  assert.deepEqual(sets(), [{ x: 1, text: "at 1" }]);
  host.requests.length = 0;
  setX(2);
  await tick();
  assert.deepEqual(sets(), [{ x: 2 }, { text: "at 2" }]);
});

test("canvasEach puts each item on the canvas itself, in order, and a control focuses it", async () => {
  const host = fresh();
  const [items, setItems] = signal(["a", "b"]);
  const control = textControl();
  const opened = openWindow({ title: "Board" }, () =>
    canvasEach(items, (i) => i, (item) => label({ text: item }), { control, edit: true }),
  );
  host.streams[0].part({ kind: "opened", window: 1, width: 360, height: 240 });
  await opened;
  await tick();
  const ops = () => host.commits().flat();
  const board = ops().find((op) => op.op === "create" && op.type === "canvas") as { id: number };
  const on = () => ops().flatMap((op) => (op.op === "insert" && op.parent === board.id ? [op.index] : []));
  assert.deepEqual(on(), [0, 1]);
  assert.ok(!ops().some((op) => op.op === "set" && op.id === board.id && "control" in op.props));

  host.requests.length = 0;
  setItems(["b", "a"]);
  control.focus();
  await tick();
  assert.deepEqual(on(), [0, 1], "raised by moving, not made again");
  assert.ok(!ops().some((op) => op.op === "create"));
  assert.deepEqual(ops().filter((op) => op.op === "set" && op.id === board.id), [{ op: "set", id: board.id, props: { focus: true } }]);
});

test("widgets hand their values to handlers, and the window follows resizes", async () => {
  const host = fresh();
  const seen: unknown[] = [];
  const opened = openWindow({ title: "Form" }, () =>
    vstack(
      {},
      checkbox({ label: "On", onChange: (v) => seen.push(["check", v]) }),
      textField({ placeholder: "Name", bind: { doc: "d1", path: "name" }, onSubmit: (v) => seen.push(["submit", v]) }),
      menu({ label: "File", options: ["New", "Open"], onChoose: (v) => seen.push(["choose", v]) }),
    ),
  );
  host.streams[0].part({ kind: "opened", window: 2, width: 300, height: 200 });
  const win = await opened;
  await tick();
  const creates = host.commits()[0].filter((op) => op.op === "create") as { id: number; type: string; props: Record<string, unknown> }[];
  const check = creates.find((c) => c.type === "checkbox")!;
  const field = creates.find((c) => c.type === "text_field")!;
  const actions = creates.find((c) => c.type === "menu")!;
  assert.deepEqual(withoutSrc(actions.props), { label: "File", options: ["New", "Open"] }, "handlers stay in the app");
  assert.deepEqual(field.props.bind, { doc: "d1", path: "name" }, "bind goes to the compositor as is");
  assert.ok(!host.commits()[0].some((op) => op.op === "listen" && op.id === check.id), "only clicks need listening");
  host.streams[0].part({ kind: "event", node: check.id, event: "change", value: true });
  host.streams[0].part({ kind: "event", node: field.id, event: "submit", value: "Ada" });
  host.streams[0].part({ kind: "event", node: actions.id, event: "choose", value: "Open" });
  assert.deepEqual(seen, [["check", true], ["submit", "Ada"], ["choose", "Open"]]);
  assert.deepEqual(win.size(), { width: 300, height: 200 });
  host.streams[0].part({ kind: "resized", width: 640, height: 480 });
  assert.deepEqual(win.size(), { width: 640, height: 480 });
});

test("a context menu goes to the compositor as context_menu and its choice to onContextMenu", async () => {
  const host = fresh();
  const seen: string[] = [];
  const [items, setItems] = signal<string[]>(["Play next"]);
  const opened = openWindow({ title: "Songs" }, () =>
    virtualList(
      { count: 3, rowHeight: 20, selectable: "multiple", contextMenu: items, onContextMenu: (v) => seen.push(v) },
      (i) => label({ text: `Song ${i}` }),
    ),
  );
  host.streams[0].part({ kind: "opened", window: 2, width: 300, height: 200 });
  await opened;
  await tick();
  const list = host.commits()[0].find((op) => op.op === "create" && op.type === "vlist") as { id: number };
  const sets = (id: number) =>
    host.commits().flat().filter((op) => op.op === "set" && op.id === id) as { props: Record<string, unknown> }[];
  assert.deepEqual(
    sets(list.id).map((s) => s.props.context_menu).filter(Boolean),
    [["Play next"]],
    "sent under the compositor's name",
  );
  setItems(["Play next", "Remove"]);
  await tick();
  assert.deepEqual(sets(list.id).at(-1)?.props, { context_menu: ["Play next", "Remove"] });
  host.streams[0].part({ kind: "event", node: list.id, event: "context", value: "Remove" });
  assert.deepEqual(seen, ["Remove"]);
});

test("a node listens for a secondary click only when it's asked to hear it", async () => {
  const host = fresh();
  const seen: unknown[] = [];
  const opened = openWindow({ title: "Game" }, () => vstack({ onSecondaryClick: (e) => seen.push(e) }, label({ text: "Board" })));
  host.streams[0].part({ kind: "opened", window: 2, width: 300, height: 200 });
  await opened;
  await tick();
  const listens = host.commits()[0].filter((op) => op.op === "listen") as { id: number; events: string[] }[];
  assert.deepEqual(listens.map((l) => l.events), [["secondary"]]);
  const at = { x: 12, y: 4, w: 280, h: 20 };
  host.streams[0].part({ kind: "event", node: listens[0].id, event: "secondary", value: at });
  assert.deepEqual(seen, [at]);
});

test("a drag-out list and a list taking drops on some rows hear the drop and where it came from", async () => {
  const host = fresh();
  const seen: [number, number][] = [];
  const opened = openWindow({ title: "Songs" }, () =>
    vstack(
      {},
      virtualList({ count: 3, rowHeight: 20, dropRows: () => [1, 2], onDrop: (row, source) => seen.push([row, source]) }, (i) =>
        label({ text: `List ${i}` }),
      ),
      virtualList({ count: 9, rowHeight: 20, selectable: "multiple", dragOut: true }, (i) => label({ text: `Song ${i}` })),
    ),
  );
  host.streams[0].part({ kind: "opened", window: 2, width: 300, height: 200 });
  await opened;
  await tick();
  const lists = host.commits()[0].filter((op) => op.op === "create" && op.type === "vlist") as {
    id: number;
    props: Record<string, unknown>;
  }[];
  const [side, songs] = lists;
  assert.equal(songs.props.drag_out, true, "sent under the compositor's name");
  const sets = host.commits().flat().filter((op) => op.op === "set" && op.id === side.id) as { props: Record<string, unknown> }[];
  assert.deepEqual(sets.map((s) => s.props.drop_rows).filter(Boolean), [[1, 2]]);
  host.streams[0].part({ kind: "event", node: side.id, event: "drop", value: { row: 2, source: songs.id } });
  host.streams[0].part({ kind: "event", node: side.id, event: "drop", value: { row: "x" } });
  assert.deepEqual(seen, [[2, songs.id]], "a malformed drop is left out");
});

test("text widgets report selections to apps that listen, and a control selects and focuses", async () => {
  const host = fresh();
  const seen: unknown[] = [];
  const find = textControl();
  const opened = openWindow({ title: "Find" }, () =>
    textArea({ value: "hello world", control: find, onSelect: (v) => seen.push(v) }),
  );
  host.streams[0].part({ kind: "opened", window: 3, width: 300, height: 200 });
  await opened;
  await tick();
  const [first] = host.commits();
  const area = first.find((op) => op.op === "create") as { id: number; props: Record<string, unknown> };
  assert.ok(!("control" in area.props) && !("onSelect" in area.props), "both stay in the app");
  assert.ok(first.some((op) => op.op === "listen" && op.id === area.id && op.events.includes("select")));
  host.streams[0].part({ kind: "event", node: area.id, event: "select", value: [6, 11] });
  assert.deepEqual(seen, [[6, 11]]);
  find.select(6, 11);
  find.select(6, 11);
  find.focus();
  find.addUndo([7, 8]);
  find.addUndo([]);
  await tick();
  assert.deepEqual(host.commits()[1], [
    { op: "set", id: area.id, props: { selection: [6, 11] } },
    { op: "set", id: area.id, props: { selection: [6, 11] } },
    { op: "set", id: area.id, props: { focus: true } },
    { op: "set", id: area.id, props: { undo_group: [7, 8] } },
  ], "each call is sent, repeats too (an empty undo group isn't)");
});

test("eachInRow keeps its children in a row", async () => {
  const host = fresh();
  const [tags, setTags] = signal(["home"]);
  const opened = openWindow({ title: "Tags" }, () => eachInRow(tags, (t) => t, (t) => label({ text: t }), { wrap: true }));
  host.streams[0].part({ kind: "opened", window: 1, width: 360, height: 240 });
  await opened;
  await tick();
  const row = host.commits().flat().find((op) => op.op === "create" && op.type === "hstack") as { id: number };
  host.requests.length = 0;
  setTags(["home", "travel"]);
  await tick();
  assert.ok(host.commits().flat().some((op) => op.op === "insert" && op.parent === row.id && op.index === 1));
});

test("the Find action shows its field, then focuses it with all its text selected", async () => {
  const host = fresh();
  const field = textControl();
  const did: string[] = [];
  const opened = openWindow({ title: "Contacts" }, () => textField({ value: "ann", control: field }));
  host.streams[0].part({ kind: "opened", window: 3, width: 300, height: 200 });
  await opened;
  await tick();
  const { id } = host.commits()[0].find((op) => op.op === "create") as { id: number };
  const find = findAction(field, "Find Contact", { show: () => did.push("shown") });
  assert.deepEqual([find.id, find.label, find.enabled], ["find", "Find Contact", true]);
  find.run();
  await tick();
  assert.deepEqual(did, ["shown"]);
  assert.deepEqual(host.commits()[1], [
    { op: "set", id, props: { focus: true } },
    { op: "set", id, props: { selection: [0, 0x7fffffff] } },
  ]);
  assert.equal(findAction(field, "Find Contact", { enabled: false }).enabled, false);
});

test("a node with onKey asks for key events, hears them, and may be a Tab stop", async () => {
  const host = fresh();
  const seen: KeyEvent[] = [];
  const opened = openWindow({ title: "Keys" }, () => group({ focusable: true, onKey: (e) => seen.push(e) }));
  host.streams[0].part({ kind: "opened", window: 3, width: 300, height: 200 });
  await opened;
  await tick();
  const [first] = host.commits();
  const target = first.find((op) => op.op === "create") as { id: number; props: Record<string, unknown> };
  assert.equal(target.props.focusable, true);
  assert.ok(!("onKey" in target.props), "the handler stays in the app");
  assert.ok(first.some((op) => op.op === "listen" && op.id === target.id && op.events.includes("key")));
  const value = { key: "ArrowLeft", mods: { shift: false, ctrl: false, alt: false, logo: false } };
  host.streams[0].part({ kind: "event", node: target.id, event: "key", value });
  assert.deepEqual(seen, [value]);
});

test("a draggable node sends its drag key and drop target, and hears where it was dropped", async () => {
  const host = fresh();
  const seen: (string | null)[] = [];
  const opened = openWindow({ title: "Drag" }, () =>
    rect({ drag: { group: "3", rank: 1 }, dropTarget: "3", onClick: () => {}, onDragDrop: (t) => seen.push(t) }),
  );
  host.streams[0].part({ kind: "opened", window: 3, width: 300, height: 200 });
  await opened;
  await tick();
  const target = host.commits()[0].find((op) => op.op === "create") as { id: number; props: Record<string, unknown> };
  assert.deepEqual(target.props.drag, { group: "3", rank: 1 });
  assert.equal(target.props.drop_target, "3");
  for (const value of [{ target: "5" }, { target: null }, { target: 5 }, null]) {
    host.streams[0].part({ kind: "event", node: target.id, event: "drag_drop", value });
  }
  assert.deepEqual(seen, ["5", null], "a malformed drop is left out");
});

test("a virtual list makes rows as they come into view and drops them as they leave", async () => {
  const host = fresh();
  const made: number[] = [];
  const opened = openWindow({ title: "Long" }, () =>
    virtualList({ count: 1000, rowHeight: 20, overscan: 1 }, (i) => {
      made.push(i);
      return label({ text: `Row ${i}` });
    }),
  );
  host.streams[0].part({ kind: "opened", window: 3, width: 300, height: 200 });
  await opened;
  await tick();
  const vlist = (host.commits()[0].find((op) => op.op === "create" && op.type === "vlist") as { id: number; props: Record<string, unknown> });
  assert.equal(vlist.props.row_height, 20);
  host.streams[0].part({ kind: "event", node: vlist.id, event: "range", value: [0, 4] });
  assert.deepEqual(made, [0, 1, 2, 3, 4, 5], "visible rows plus one");
  await tick();
  const indexes = host.commits().flat().filter((op) => op.op === "set" && "index" in op.props);
  assert.equal(indexes.length, 6, "each row says its index");
  host.requests.length = 0;
  host.streams[0].part({ kind: "event", node: vlist.id, event: "range", value: [10, 14] });
  await tick();
  assert.deepEqual(made.slice(6), [9, 10, 11, 12, 13, 14, 15]);
  assert.equal(host.commits().flat().filter((op) => op.op === "destroy").length, 6, "the first rows left");
});

test("what an each makes again goes with its row when a virtual list drops the row", async () => {
  // A row whose content is made again when `n` changes (a grid's tiles, when
  // its columns do). After the list drops the row, nothing made in it may go on
  // changing nodes the compositor has destroyed with it.
  const host = fresh();
  const [n, setN] = signal(1);
  const opened = openWindow({ title: "Grid" }, () =>
    virtualList({ count: 100, rowHeight: 20, overscan: 0 }, (i) =>
      each(
        () => [n()],
        String,
        () => label({ text: () => `Row ${i} of ${n()}` }),
      ),
    ),
  );
  host.streams[0].part({ kind: "opened", window: 3, width: 300, height: 200 });
  await opened;
  await tick();
  const vlist = host.commits()[0].find((op) => op.op === "create" && op.type === "vlist") as { id: number };
  host.streams[0].part({ kind: "event", node: vlist.id, event: "range", value: [0, 4] });
  setN(2); // the rows' content is made again
  host.streams[0].part({ kind: "event", node: vlist.id, event: "range", value: [10, 14] }); // rows 0 to 4 go
  await tick();
  const ops = host.commits().flat();
  const destroyed = new Set(ops.filter((op) => op.op === "destroy").map((op) => op.id));
  // Children go with a destroyed node: everything made under rows 0 to 4.
  const parentOf = new Map(ops.filter((op) => op.op === "insert").map((op) => [op.child, op.parent]));
  const gone = (id: number): boolean => destroyed.has(id) || (parentOf.has(id) && gone(parentOf.get(id)!));
  host.requests.length = 0;
  setN(3);
  await tick();
  const stale = host.commits().flat().filter((op) => "id" in op && gone(op.id as number));
  assert.deepEqual(stale, [], "no ops for nodes destroyed with their row");
});

test("scrolling a virtual list from code makes the rows it will show in the same commit", async () => {
  const host = fresh();
  const made: number[] = [];
  const control = listControl();
  const opened = openWindow({ title: "Long" }, () =>
    virtualList({ count: 100, rowHeight: 20, overscan: 1, control }, (i) => {
      made.push(i);
      return label({ text: `Row ${i}` });
    }),
  );
  host.streams[0].part({ kind: "opened", window: 3, width: 300, height: 200 });
  await opened;
  await tick();
  const vlist = host.commits()[0].find((op) => op.op === "create" && op.type === "vlist") as { id: number };
  // Before the list says what it shows, there's nothing to go by.
  control.scrollTo(50);
  assert.deepEqual(made, []);
  host.streams[0].part({ kind: "event", node: vlist.id, event: "range", value: [0, 4] });
  await tick();
  made.length = 0;
  host.requests.length = 0;

  control.scrollTo(50);
  await tick();
  assert.deepEqual(made, [49, 50, 51, 52, 53, 54, 55], "five rows from 50, and one either side");
  assert.equal(host.commits().length, 1, "with the scroll, in one commit");
  const ops = host.commits()[0];
  assert.ok(ops.some((op) => op.op === "set" && op.id === vlist.id && op.props.scroll_to_row === 50));
  assert.ok(!ops.some((op) => op.op === "destroy"), "rows still shown stay until the compositor says");

  // Near the end the list can't put the row at the top: the last rows show.
  made.length = 0;
  control.scrollTo(98);
  assert.deepEqual(made, [94, 95, 96, 97, 98, 99]);
});

test("a virtual list with onReorder asks for dragging and hears where rows were dropped", async () => {
  const host = fresh();
  const moves: [number, number][] = [];
  const opened = openWindow({ title: "Order" }, () =>
    vstack(
      {},
      virtualList({ count: 5, rowHeight: 20, onReorder: (from, to) => moves.push([from, to]) }, (i) => label({ text: `Row ${i}` })),
      virtualList({ count: 5, rowHeight: 20 }, (i) => label({ text: `Fixed ${i}` })),
    ),
  );
  host.streams[0].part({ kind: "opened", window: 3, width: 300, height: 200 });
  await opened;
  await tick();
  const [list, fixed] = host.commits()[0].filter((op) => op.op === "create" && op.type === "vlist") as {
    id: number;
    props: Record<string, unknown>;
  }[];
  assert.equal(list.props.reorder, true, "the compositor is told the rows drag");
  assert.equal(fixed.props.reorder, undefined, "a list without onReorder doesn't");
  // A list can stop and start its rows dragging (a playlist while it's sorted).
  const [canDrag, setCanDrag] = signal(true);
  openWindow({ title: "Sorted" }, () => virtualList({ count: 3, rowHeight: 20, onReorder: () => {}, reorderable: canDrag }, (i) => label({ text: `${i}` })));
  host.streams[1].part({ kind: "opened", window: 4, width: 300, height: 200 });
  await tick();
  // Node ids are each window's own, so look at the second window's commits.
  const second = () => host.requests.filter((r) => r.method === "commit" && (r.params as { window: number }).window === 4).map((r) => (r.params as { ops: SceneOp[] }).ops);
  const sorted = second().flat().find((op) => op.op === "create" && op.type === "vlist") as { id: number };
  setCanDrag(false);
  await tick();
  assert.deepEqual(second().at(-1), [{ op: "set", id: sorted.id, props: { reorder: false } }]);
  host.streams[0].part({ kind: "event", node: list.id, event: "reorder", value: [3, 1] });
  assert.deepEqual(moves, [[3, 1]]);
  // A malformed event is dropped, not passed on.
  host.streams[0].part({ kind: "event", node: list.id, event: "reorder", value: [3] });
  host.streams[0].part({ kind: "event", node: list.id, event: "reorder", value: ["a", 1] });
  assert.deepEqual(moves, [[3, 1]]);
  // reorder isn't one of the events an app must ask for: no listen op.
  assert.ok(!host.commits().flat().some((op) => op.op === "listen" && op.id === list.id));
});

test("rows go to the compositor as ranges and come back as indexes", () => {
  assert.deepEqual(toRanges([5, 1, 2, 3, 9, 2, -1, 1.5]), [[1, 3], [5, 5], [9, 9]]);
  assert.deepEqual(toRanges([]), []);
  assert.deepEqual(fromRanges([[1, 3], [9, 9]]), [1, 2, 3, 9]);
  assert.deepEqual(fromRanges([[3, 1], [2], "x", [4, 4]]), [4]);
  assert.deepEqual(fromRanges(null), []);
  assert.deepEqual(nextSort(undefined, "title"), { key: "title", dir: "asc" });
  assert.deepEqual(nextSort({ key: "title", dir: "asc" }, "title"), { key: "title", dir: "desc" });
  assert.deepEqual(nextSort({ key: "title", dir: "desc" }, "artist"), { key: "artist", dir: "asc" });
});

test("a table sends its columns and selection and hears selections, activations, sorts and widths", async () => {
  const host = fresh();
  const [selected, setSelected] = signal<number[]>([2]);
  const heard: unknown[] = [];
  const opened = openWindow({ title: "Songs" }, () =>
    table(
      {
        count: 100,
        rowHeight: 24,
        selectable: "multiple",
        selected,
        columns: [
          { key: "title", title: "Title", width: 200, grow: 1, sortable: true },
          { key: "time", title: "Time", width: 60, minWidth: 50, align: "right" },
        ],
        sort: { key: "title", dir: "asc" },
        onSelectionChange: (rows) => heard.push(["selection", rows]),
        onActivate: (row) => heard.push(["activate", row]),
        onSort: (key) => heard.push(["sort", key]),
        onColumnsChange: (widths) => heard.push(["columns", widths]),
      },
      (i) => label({ text: `Song ${i}` }),
    ),
  );
  host.streams[0].part({ kind: "opened", window: 3, width: 300, height: 200 });
  await opened;
  await tick();
  const ops = host.commits().flat();
  const list = ops.find((op) => op.op === "create" && op.type === "vlist") as { id: number; props: Record<string, unknown> };
  assert.equal(list.props.selectable, "multiple");
  assert.deepEqual(list.props.sort, { key: "title", dir: "asc" });
  const set = (key: string) => ops.filter((op) => op.op === "set" && op.id === list.id && key in op.props).map((op) => (op as { props: Record<string, unknown> }).props[key]);
  assert.deepEqual(set("selected"), [[[2, 2]]], "selected rows go as ranges");
  assert.deepEqual(set("columns"), [[
    { key: "title", title: "Title", width: 200, grow: 1, sortable: true },
    { key: "time", title: "Time", width: 60, align: "right", min_width: 50 },
  ]]);
  const event = (event: string, value: unknown) => host.streams[0].part({ kind: "event", node: list.id, event, value });
  event("selection", [[0, 1], [5, 5]]);
  event("activate", 5);
  event("activate", "x");
  event("sort", "time");
  event("sort", 3);
  event("columns", { title: 240, time: 70, junk: "x" });
  assert.deepEqual(heard, [
    ["selection", [0, 1, 5]],
    ["activate", 5],
    ["sort", "time"],
    ["columns", { title: 240, time: 70 }],
  ]);
  // Echoing what the compositor reported sends nothing.
  const before = host.commits().length;
  setSelected([0, 1, 5]);
  await tick();
  assert.equal(host.commits().length, before);
  setSelected([7, 8, 9]);
  await tick();
  assert.deepEqual(host.commits().at(-1), [{ op: "set", id: list.id, props: { selected: [[7, 9]] } }]);
  // After the user changes it, a selection the compositor doesn't show is sent,
  // even one sent before.
  event("selection", [[1, 1]]);
  setSelected([0, 1, 5]);
  await tick();
  assert.deepEqual(host.commits().at(-1), [{ op: "set", id: list.id, props: { selected: [[0, 1], [5, 5]] } }]);
  // None of these is an event an app must ask for.
  assert.ok(!host.commits().flat().some((op) => op.op === "listen" && op.id === list.id));
});

test("a virtual list's rows stop following signals when the list goes", async () => {
  const host = fresh();
  const [shown, setShown] = signal(true);
  const [name, setName] = signal("a");
  const opened = openWindow({ title: "Rows" }, () =>
    vstack(
      {},
      each(
        () => (shown() ? ["list"] : []),
        (k) => k,
        () => virtualList({ count: 3, rowHeight: 20 }, (i) => label({ text: () => `${name()} ${i}` })),
      ),
    ),
  );
  host.streams[0].part({ kind: "opened", window: 3, width: 300, height: 200 });
  await opened;
  await tick();
  const vlist = host.commits()[0].find((op) => op.op === "create" && op.type === "vlist") as { id: number };
  host.streams[0].part({ kind: "event", node: vlist.id, event: "range", value: [0, 2] });
  await tick();
  setShown(false);
  await tick();
  host.requests.length = 0;
  setName("b");
  await tick();
  assert.deepEqual(host.commits(), [], "nothing is sent for rows that are gone");
});

test("a delete gives back the change set that undoing it takes", async () => {
  const host = fresh();
  host.answer = (_to, method) => ({ change_set: method === "delete" ? 7 : 8 });
  const set = await db.remove("a");
  assert.equal(set, 7);
  assert.equal(await db.undo(set), 8);
  assert.deepEqual(host.requests, [
    { to: "db", method: "delete", params: { id: "a" } },
    { to: "db", method: "undo", params: { change_set: 7 } },
  ]);
});

test("erasing many documents goes in batches, adding up what they free", async () => {
  const host = fresh();
  host.answer = (_to, _method, params) => {
    const n = (params as { ids: string[] }).ids.length;
    return { docs: n, synced: 1, bytes: 10 * n, blobs: n, blob_bytes: 100 * n };
  };
  const ids = Array.from({ length: 1001 }, (_, i) => `d${i}`);
  assert.deepEqual(await db.erase(ids), { docs: 1001, synced: 2, bytes: 10_010, blobs: 1001, blob_bytes: 100_100 });
  assert.deepEqual(host.requests.map((r) => r.params), [
    { ids: ids.slice(0, 1000), dry_run: false },
    { ids: ["d1000"], dry_run: false },
  ]);
  host.requests.length = 0;
  assert.equal((await db.eraseSize(["a"])).blob_bytes, 100);
  assert.deepEqual(host.requests.map((r) => [r.to, r.method, r.params]), [["db", "erase", { ids: ["a"], dry_run: true }]]);
  host.requests.length = 0;
  await db.erase(["a"], { everywhere: true });
  assert.deepEqual(host.requests.map((r) => r.params), [{ ids: ["a"], dry_run: false, everywhere: true }]);
});

test("the clipboard goes through the compositor", async () => {
  const host = fresh();
  host.answer = (_, method) => (method === "get_clipboard" ? { text: "hi" } : null);
  assert.deepEqual(await clipboard(), { text: "hi" });
  await setClipboard("note", "d2");
  assert.deepEqual(host.requests.at(-1), { to: "compositor", method: "set_clipboard", params: { text: "note", doc: "d2" } });
});

test("sound.play finds the app's own sounds first, then asks synthd by name", async () => {
  const host = fresh();
  host.answer = () => ({ id: "7", duration: 0.3 });
  const beep = { sound: { nodes: [{ node: "oscillator" as const, frequency: 880 }], length: 0.1 } };
  sound.undefineAll();
  assert.deepEqual(await sound.play("success"), { id: "7", duration: 0.3 });
  sound.define({ success: beep });
  await sound.play("success");
  await sound.play(beep);
  await sound.stop("7");
  await sound.play("wake", { alarm: true });
  await sound.play(beep, { alarm: true });
  assert.deepEqual(host.requests, [
    { to: "synth", method: "play", params: { name: "success" } },
    { to: "synth", method: "play", params: beep },
    { to: "synth", method: "play", params: beep },
    { to: "synth", method: "stop", params: { id: "7" } },
    { to: "synth", method: "play", params: { name: "wake", alarm: true } },
    { to: "synth", method: "play", params: { ...beep, alarm: true } },
  ]);
  assert.equal("alarm" in beep, false, "the app's sound isn't changed");
  assert.throws(() => sound.define({ odd: {} as never }), /neither a sound nor a melody/);
  sound.undefineAll();
});

test("permissions.request asks perm, waiting as long as a prompt may", async () => {
  const host = fresh();
  host.answer = (_to, method) => (method === "request" ? { granted: true } : { grants: [{ id: 1, app: "a.b", capability: "network", granted: 0, by: "user" }] });
  assert.equal(await permissions.request([{ type: "Note", access: ["read"] }], "to list your notes"), true);
  assert.deepEqual(host.requests[0], {
    to: "perm",
    method: "request",
    params: { rules: [{ type: "Note", access: ["read"] }], reason: "to list your notes" },
    options: { timeoutMs: 600000 },
  });
  const grants = await permissions.granted();
  assert.equal(grants.length, 1);
  assert.deepEqual(host.requests[1], { to: "perm", method: "grants", params: {} });
});

test("web.open streams a page: its id, where it goes, and steering it", async () => {
  const host = fresh();
  const urls: string[] = [];
  const history: [boolean, boolean][] = [];
  let noRoom = 0;
  const opening = web.open("example.com", { onUrl: (u) => urls.push(u), onHistory: (b, f) => history.push([b, f]), onNoRoom: () => noRoom++ });
  const s = host.streams[0];
  assert.deepEqual([s.to, s.method, s.params], ["web", "open", { url: "example.com" }]);
  s.part({ event: "opened", id: "2" });
  const page = await opening;
  assert.equal(page.id, "2");
  s.part({ event: "url", url: "https://example.com/" });
  s.part({ event: "history", back: true, forward: false });
  assert.deepEqual(urls, ["https://example.com/"]);
  assert.deepEqual(history, [[true, false]]);
  s.part({ event: "no_room" });
  s.part({ event: "stopped" });
  assert.equal(noRoom, 1);
  await page.navigate("servo.org");
  await page.back();
  assert.deepEqual(
    host.requests.map((r) => [r.method, r.params]),
    [["navigate", { id: "2", url: "servo.org" }], ["back", { id: "2" }]],
  );
  s.part({ event: "crashed", reason: "out of memory" });
  assert.equal(await page.closed, "out of memory");
  page.close();
  assert.equal(s.cancelled, true, "closing ends the stream");
});

test("pdf.open streams a document: its pages and sizes, failed pages, and closing", async () => {
  const host = fresh();
  const failed: [number, string][] = [];
  const slow: [number, boolean][] = [];
  const opening = pdf.open("d1", {
    onFailed: (page, reason) => failed.push([page, reason]),
    onSlow: (page, is) => slow.push([page, is]),
  });
  const s = host.streams[0];
  assert.deepEqual([s.to, s.method, s.params], ["pdf", "open", { doc: "d1" }]);
  s.part({ event: "opened", id: "4", pages: 3, sizes: [{ width: 612, height: 792, count: 2 }, { width: 792, height: 612, count: 1 }] });
  const doc = await opening;
  assert.deepEqual([doc.id, doc.pages, pdf.pageId(doc.id, 2)], ["4", 3, "4/2"]);
  assert.deepEqual(doc.sizes, [{ width: 612, height: 792 }, { width: 612, height: 792 }, { width: 792, height: 612 }]);
  s.part({ event: "slow", page: 1 });
  s.part({ event: "drawn", page: 1 });
  s.part({ event: "slow", page: 2 });
  assert.deepEqual(slow, [[1, true], [1, false], [2, true]]);
  s.part({ event: "failed", page: 2, reason: "took too long" });
  assert.deepEqual(slow.at(-1), [2, false], "a failed page isn't slow any more");
  assert.deepEqual(failed, [[2, "took too long"]]);
  s.part({ event: "crashed", reason: "the worker kept failing" });
  assert.equal(await doc.closed, "the worker kept failing");
  doc.close();
  assert.equal(s.cancelled, true, "closing ends the stream");

  // A refusal before it opens rejects, with its code.
  const refused = pdf.open("d2");
  host.streams[1].end(Object.assign(new Error("it needs a password"), { code: "locked" }));
  await assert.rejects(refused, (e: Error & { code?: string }) => e.code === "locked");
});

test("printing.print asks for the dialog, and says which job or that it was cancelled", async () => {
  const host = fresh();
  host.answer = () => ({ job: 7 });
  assert.equal(await printing.print("d1"), 7);
  const [asked] = host.requests;
  assert.deepEqual([asked.to, asked.method, asked.params], ["print", "ask", { doc: "d1" }]);
  assert.ok((asked.options?.timeoutMs ?? 0) >= 600_000, "it waits for the user");
  host.answer = () => ({});
  assert.equal(await printing.print("d1"), undefined);
  const page = { title: "Shopping", text: "Milk" };
  await printing.print(page);
  assert.deepEqual(host.requests[2].params, { page });
  await printing.print("d1", { sides: "short" });
  assert.deepEqual(host.requests[3].params, { doc: "d1", sides: "short" });
  const mods = { shift: false, ctrl: false, alt: false, logo: false };
  assert.ok(printing.isPrintKey({ key: "p", mods: { ...mods, logo: true } }));
  assert.ok(!printing.isPrintKey({ key: "p", mods }));
});

test("a page saved as a PDF says so for a moment, and one that fails rejects", async () => {
  const host = fresh();
  let rows = 0;
  const opened = openWindow({ title: "Mail" }, () => printing.status((n) => (rows = n)));
  host.streams[0].part({ kind: "opened", window: 4, width: 300, height: 240 });
  const win = await opened;
  await tick();
  host.answer = () => ({ saved: true });
  assert.equal(await printing.print({ title: "Lunch", text: "Noon" }), undefined, "there's no job");
  await tick();
  const texts = host.commits().flat().flatMap((op) => ("props" in op && typeof op.props?.text === "string" ? [op.props.text] : []));
  assert.ok(texts.includes("Saved “Lunch” as a PDF, with your documents"), String(texts));
  assert.equal(rows, 1);
  host.answer = () => ({});
  await printing.print({ title: "Dinner", text: "Six" });
  await tick();
  assert.equal(rows, 1, "cancelled, there's nothing to say");
  win.close();
});

const job = (over: Partial<PrintJob>): PrintJob => ({
  id: 1,
  title: "Notes",
  printer: "a",
  printerName: "Laser",
  state: "sending",
  pages: 3,
  sent: 1,
  created: 0,
  ...over,
});

test("a print job's progress, in words", () => {
  const says = (over: Partial<PrintJob>) => printing.jobText(job(over));
  assert.equal(says({}), "Printing “Notes” on Laser, page 2 of 3");
  assert.equal(says({ sent: 3 }), "Printing “Notes” on Laser, page 3 of 3");
  assert.equal(says({ pages: 1, sent: 0 }), "Printing “Notes” on Laser");
  assert.equal(says({ problem: "out of paper" }), "“Notes” is held up on Laser: out of paper");
  assert.equal(says({ state: "waiting" }), "“Notes” is waiting to print on Laser");
  assert.equal(says({ state: "done" }), "Printed “Notes” on Laser");
  assert.equal(says({ state: "failed", error: "it has 3 pages" }), "“Notes” didn't print: it has 3 pages");
});

test("printing.status shows jobs going, and those that failed until they're dismissed", async () => {
  const host = fresh();
  const opened = openWindow({ title: "Reader" }, () => printing.status());
  host.streams[0].part({ kind: "opened", window: 4, width: 300, height: 240 });
  const win = await opened;
  await tick();
  const s = host.streams.find((s) => s.to === "print")!;
  assert.equal(s.method, "watch");
  const texts = () => {
    const now = new Map<number, unknown>();
    for (const op of host.commits().flat()) {
      if (op.op === "set" && "text" in op.props) now.set(op.id, op.props.text);
      if (op.op === "remove") now.delete(op.child);
    }
    return [...now.values()];
  };
  s.part({ jobs: [job({ id: 1, state: "failed", error: "old" })] });
  await tick();
  assert.ok(!texts().some((t) => String(t).includes("old")), "from before the window opened");
  s.part({ jobs: [job({ id: 2 })] });
  await tick();
  assert.ok(texts().includes("Printing “Notes” on Laser, page 2 of 3"));
  s.part({ jobs: [job({ id: 2, state: "failed", error: "the paper is jammed" })] });
  await tick();
  assert.ok(texts().includes("“Notes” didn't print: the paper is jammed"));
  win.close();
  assert.ok(s.cancelled, "closing the window stops the watch");
});

test("video.open plays a video: its size, steering, the end, and closing", async () => {
  const host = fresh();
  let ended = 0;
  const positions: [number, boolean][] = [];
  const buffering: boolean[] = [];
  const opening = video.open("v1", {
    onEnded: () => ended++,
    onPosition: (f, p) => positions.push([f, p]),
    onBuffering: (b) => buffering.push(b),
  });
  const s = host.streams[0];
  assert.deepEqual([s.to, s.method, s.params], ["video", "open", { doc: "v1" }]);
  s.part({ event: "opened", id: "2", width: 1920, height: 1080, frame_rate: 30, frames: 600 });
  const v = await opening;
  assert.deepEqual([v.id, v.width, v.height, v.frameRate, v.frames], ["2", 1920, 1080, 30, 600]);
  await v.play();
  await v.seek(90);
  await v.pause();
  assert.deepEqual(
    host.requests.map((r) => [r.method, r.params]),
    [["play", { id: "2" }], ["seek", { id: "2", frame: 90 }], ["pause", { id: "2" }]],
  );
  s.part({ event: "position", frame: 90, playing: true });
  s.part({ event: "buffering", buffering: true });
  s.part({ event: "buffering", buffering: false });
  s.part({ event: "ended" });
  assert.equal(ended, 1);
  assert.deepEqual(positions, [[90, true]]);
  assert.deepEqual(buffering, [true, false]);
  s.part({ event: "failed", reason: "the stream changed size partway" });
  assert.equal(await v.closed, "the stream changed size partway");
  v.close();
  assert.equal(s.cancelled, true, "closing ends the stream");

  const refused = video.open("v2");
  host.streams[1].end(Object.assign(new Error("no decoder"), { code: "no_decoder" }));
  await assert.rejects(refused, (e: Error & { code?: string }) => e.code === "no_decoder");
});

test("page sizes come as runs: one per page, never more, and every page has one", () => {
  assert.deepEqual(pdf.expandSizes([{ width: 1, height: 2, count: 5 }], 2), [{ width: 1, height: 2 }, { width: 1, height: 2 }]);
  assert.deepEqual(pdf.expandSizes([{ width: 1, height: 2, count: 1 }], 2), [{ width: 1, height: 2 }, { width: 1, height: 2 }]);
  assert.deepEqual(pdf.expandSizes([], 1), [{ width: 612, height: 792 }]);
});

test("opens.onOpen hears each document opened in the app, from session", () => {
  const host = fresh();
  const heard: [string, string][] = [];
  const stop = opens.onOpen((doc, type) => heard.push([doc, type]));
  const s = host.streams[0];
  assert.deepEqual([s.to, s.method, s.params], ["session", "opens", null]);
  s.part({ doc: "d1", type: "Document" });
  s.part({ doc: "d2", type: "Document" });
  assert.deepEqual(heard, [["d1", "Document"], ["d2", "Document"]]);
  stop();
  assert.equal(s.cancelled, true);
});

test("a list of pages: row height follows a signal, rows on screen are told, and a control scrolls and focuses", async () => {
  const host = fresh();
  const [height, setHeight] = signal(100);
  const seen: [number, number][] = [];
  const pages = listControl();
  pages.scrollTo(2); // before the list exists: kept, and only the last
  pages.scrollTo(3);
  const opened = openWindow({ title: "Reader" }, () =>
    virtualList(
      { count: 10, rowHeight: height, scrollKeys: true, control: pages, onVisibleRows: (a, b) => seen.push([a, b]) },
      (i) => surface({ service: "pdf", id: `4/${i + 1}`, input: false }),
    ),
  );
  host.streams[0].part({ kind: "opened", window: 3, width: 300, height: 200 });
  await opened;
  await tick();
  const ops = host.commits().flat();
  const vlist = ops.find((op) => op.op === "create" && op.type === "vlist") as { id: number; props: Record<string, unknown> };
  assert.equal(vlist.props.scroll_keys, true);
  assert.equal(vlist.props.scroll_to_row, undefined);
  const early = ops.filter((op) => op.op === "set" && op.id === vlist.id && "scroll_to_row" in op.props);
  assert.deepEqual(early.map((op) => (op as { props: unknown }).props), [{ scroll_to_row: 3 }], "asked before the list existed, sent once it does");
  assert.ok(ops.some((op) => op.op === "set" && op.id === vlist.id && op.props.row_height === 100));
  host.streams[0].part({ kind: "event", node: vlist.id, event: "range", value: [2, 3] });
  assert.deepEqual(seen, [[2, 3]]);
  await tick();
  const page = host.commits().flat().find((op) => op.op === "create" && op.type === "surface") as { props: Record<string, unknown> };
  assert.equal(page.props.input, false);

  host.requests.length = 0;
  setHeight(200);
  pages.scrollTo(4);
  pages.scrollTo(4);
  pages.scrollTo(-1);
  pages.focus();
  await tick();
  const sets = host.commits().flat().filter((op) => op.op === "set" && op.id === vlist.id).map((op) => (op as { props: unknown }).props);
  assert.deepEqual(sets, [{ row_height: 200 }, { scroll_to_row: 4 }, { scroll_to_row: 4 }, { focus: true }], "in one commit, each scroll sent");
});

test("a scroll view says when it's near its top, and holds its place for what's added there", async () => {
  const host = fresh();
  const control = scrollControl();
  let near = 0;
  const [rows, setRows] = signal([2, 3]);
  control.holdPlace(); // before there's a view: nothing to hold
  const opened = openWindow({ title: "Chat" }, () => vstack({}, scroll({ control, onNearTop: () => near++ }, each(rows, String, (r) => label({ text: () => String(r()) }))), scroll({})));
  host.streams[0].part({ kind: "opened", window: 3, width: 300, height: 200 });
  await opened;
  await tick();
  const views = host.commits().flat().filter((op) => op.op === "create" && op.type === "scroll") as { id: number; props: Record<string, unknown> }[];
  assert.deepEqual(views.map((v) => v.props.near_top), [true, undefined], "only one that asks is told");
  host.streams[0].part({ kind: "event", node: views[0].id, event: "near_top", value: null });
  assert.equal(near, 1);

  host.requests.length = 0;
  control.holdPlace();
  setRows([1, 2, 3]);
  await tick();
  assert.equal(host.commits().length, 1, "held in the commit that adds the row");
  const ops = host.commits()[0];
  assert.ok(ops.some((op) => op.op === "set" && op.id === views[0].id && op.props.scroll_hold === true));
  assert.ok(ops.some((op) => op.op === "create" && op.type === "label"));
});

test("pty.open streams a session: its id, titles, and how it exited", async () => {
  const host = fresh();
  const titles: string[] = [];
  const opening = pty.open(100, 30, (t) => titles.push(t));
  const s = host.streams[0];
  assert.deepEqual([s.to, s.method, s.params], ["pty", "open", { cols: 100, rows: 30 }]);
  s.part({ event: "opened", id: "4" });
  const session = await opening;
  assert.equal(session.id, "4");
  s.part({ event: "title", title: "vi" });
  assert.deepEqual(titles, ["vi"]);
  s.part({ event: "exited", code: 3 });
  assert.equal(await session.exited, 3);
  session.close();
  assert.equal(s.cancelled, true, "closing hangs up");
});

test("nodes are named after the app's function that made them, for the inspector", async () => {
  const host = fresh();
  const [items] = signal([{ id: "a" }]);
  const opened = openWindow({ title: "Names" }, () => {
    const noteRow = (item: () => { id: string }) => hstack({}, label({ text: () => item().id }));
    const toolbarRow = () => hstack({}, ...["New", "Open"].map((t) => button({ label: t })));
    return vstack(
      { padding: 8 },
      toolbarRow(),
      each(items, (i) => i.id, noteRow),
      label({ text: "Named by hand", debug: "Footer" }),
      label({ text: "No name", debug: false }),
    );
  });
  host.streams[0].part({ kind: "opened", window: 1, width: 300, height: 200 });
  await opened;
  await tick();
  const creates = host
    .commits()
    .flat()
    .map((op) => (op.op === "create" ? [op.type, op.props?.debug] : null))
    .filter((c) => c !== null);
  assert.deepEqual(creates, [
    ["button", "toolbarRow"], // made in a .map callback inside toolbarRow
    ["button", "toolbarRow"],
    ["hstack", "toolbarRow"],
    ["vstack", undefined], // each's own list, made in the anonymous build function
    ["label", "noteRow"], // each's rows, named after the function each was given
    ["hstack", "noteRow"],
    ["label", "Footer"],
    ["label", undefined],
    ["vstack", undefined], // the anonymous build function's own nodes have no name
  ]);
});

test("nodes say where the call that made them is, to save edits to the source", async () => {
  const host = fresh();
  let line = 0;
  const opened = openWindow({ title: "Where" }, () => {
    line = here().line;
    const pair = hstack({}, label({ text: "one" }), label({ text: "two" }));
    const named = () => button({ label: "Go", debug: false });
    return vstack({}, pair, named());
  });
  host.streams[0].part({ kind: "opened", window: 1, width: 300, height: 200 });
  await opened;
  await tick();
  const source = readFileSync(fileURLToPath(import.meta.url), "utf8").split("\n");
  const call = (n: number, text: string, from = 0) => `${n}:${source[n - 1].indexOf(text, from) + 1}`;
  const made = Object.fromEntries(
    host
      .commits()
      .flat()
      .flatMap((op) => (op.op === "create" ? [[`${op.type} ${op.props?.text ?? op.props?.label ?? ""}`, op.props?.debug_src]] : [])),
  );
  const pairLine = source[line].indexOf("label(");
  assert.deepEqual(made, {
    // Two calls on one line, told apart by their columns.
    "label one": call(line + 1, "label("),
    "label two": call(line + 1, "label(", pairLine + 1),
    "hstack ": call(line + 1, "hstack("),
    // Made inside a helper: the helper's call, whatever names it (even none).
    "button Go": call(line + 2, "button("),
    "vstack ": call(line + 3, "vstack("),
  });
});

test("stack frames are read in QuickJS's form and in V8's", () => {
  const quickjs = [
    "    at widget (/opt/moxon/apps/mail/app.js:1:31)",
    "    at <anonymous> (/opt/moxon/apps/mail/app.js:2:48)",
    "    at map (native)",
    "    at threadRow (app.js:9)",
  ].join("\n");
  assert.deepEqual(frames(quickjs), [
    { name: "widget", file: "/opt/moxon/apps/mail/app.js", line: 1, col: 31 },
    { name: null, file: "/opt/moxon/apps/mail/app.js", line: 2, col: 48 },
    { name: "map", file: null, line: 0, col: 0 },
    { name: "threadRow", file: "app.js", line: 9, col: 0 },
  ]);
  const v8 = [
    "Error",
    "    at Object.threadRow [as row] (file:///x/app.js:4:2)",
    "    at new Row (file:///x/app.js:5:2)",
    "    at file:///x/app.js:6:2",
    "    at Array.map (<anonymous>)",
    "    at async run (node:internal/test:7:9)",
  ].join("\n");
  assert.deepEqual(frames(v8), [
    { name: "threadRow", file: "file:///x/app.js", line: 4, col: 2 },
    { name: "Row", file: "file:///x/app.js", line: 5, col: 2 },
    { name: null, file: "file:///x/app.js", line: 6, col: 2 },
    { name: "map", file: null, line: 0, col: 0 },
    { name: "run", file: "node:internal/test", line: 7, col: 9 },
  ]);
});

test("a node's origin names the source file for an app run from its sources, and only the place otherwise", () => {
  // As app-host runs apps: each file a module, named by its path from the repository.
  assert.deepEqual(originOf("    at threadRow (apps/x/src/main.ts:12:5)\n    at map (native)\n"), {
    name: "threadRow",
    at: "apps/x/src/main.ts:12:5",
  });
  assert.deepEqual(originOf("    at <anonymous> (apps/x/src/main.ts:12:5)\n"), { at: "apps/x/src/main.ts:12:5" });
  // A bundle, and Node's file:// modules.
  assert.equal(originOf("    at threadRow (/opt/moxon/apps/x/app.js:9:2)\n").at, "9:2");
  assert.equal(originOf("    at row (file:///x/apps/x/src/main.ts:4:2)\n").at, "4:2");
});

test("asset() gives the hash build-app built in for a file of assets/, and refuses others", async () => {
  const { asset, assetNames } = await import("../src/assets.ts");
  assert.throws(() => asset("back.png"), /no asset "back.png"/, "an app built without assets has none");
  const g = globalThis as { __MOXON_ASSETS__?: Record<string, string> };
  g.__MOXON_ASSETS__ = { "back.png": "ab12", "AS.png": "cd34" };
  try {
    assert.equal(asset("back.png"), "ab12");
    assert.deepEqual(assetNames(), ["AS.png", "back.png"]);
    assert.throws(() => asset("toString"), /no asset/, "not the object's own properties");
  } finally {
    delete g.__MOXON_ASSETS__;
  }
});

test("on a system from before SDK 0.2, app-host is found by its old names", async () => {
  const { asset } = await import("../src/assets.ts");
  const { appId } = await import("../src/bus.ts");
  const g = globalThis as { __moxon?: unknown; __idealos?: unknown; __IDEALOS_ASSETS__?: Record<string, string> };
  const now = g.__moxon;
  delete g.__moxon;
  g.__idealos = { app: "org.example.old" };
  g.__IDEALOS_ASSETS__ = { "back.png": "ab12" };
  try {
    assert.equal(appId(), "org.example.old");
    assert.equal(asset("back.png"), "ab12");
  } finally {
    delete g.__idealos;
    delete g.__IDEALOS_ASSETS__;
    if (now !== undefined) g.__moxon = now;
  }
});

test("links on help pages go to the other pages, ignoring case, ./ and #fragments", () => {
  const pages = ["compose.html", "index.html", "Search.html"];
  assert.equal(helpTarget("compose.html", pages), "compose.html");
  assert.equal(helpTarget("./search.html#filters", pages), "Search.html");
  assert.equal(helpTarget("INDEX.HTML", pages), "index.html");
  assert.equal(helpTarget("#top", pages), undefined, "the compositor scrolls to those");
  assert.equal(helpTarget("https://example.com/compose.html", pages), undefined);
  assert.equal(helpTarget("missing.html", pages), undefined);
});

test("help pages' buttons copy what they're for and run the app's commands", () => {
  const host = fresh();
  assert.equal(helpCommand({ command: "--copy", for: "ex", text: "osctl app list" }), true);
  assert.deepEqual(host.requests.at(-1), { to: "compositor", method: "set_clipboard", params: { text: "osctl app list" } });
  assert.equal(helpCommand({ command: "--copy", for: "missing" }), false, "nothing to copy");
  const ran: string[] = [];
  const commands = { "--open-terminal": () => ran.push("terminal") };
  assert.equal(helpCommand({ command: "--open-terminal" }, commands), true);
  assert.deepEqual(ran, ["terminal"]);
  assert.equal(helpCommand({ command: "--unknown" }, commands), false);
  assert.equal(helpCommand({ command: "--toString" } as never, commands), false, "only the app's own");
});

test("links out of help open apps, Settings sections and web pages", () => {
  const pages = ["index.html", "compose.html"];
  assert.deepEqual(helpLink("compose.html#top", pages), { page: "compose.html" });
  assert.deepEqual(helpLink("app:terminal", pages), { app: "org.moxon-os.terminal" });
  assert.deepEqual(helpLink(" APP:Terminal ", pages), { app: "org.moxon-os.terminal" });
  assert.deepEqual(helpLink("settings:bluetooth", pages), { url: "settings:bluetooth" });
  assert.deepEqual(helpLink("https://example.com/a", pages), { url: "https://example.com/a" });
  for (const nothing of ["#top", "missing.html", "app:", "app:../x", "settings:a b", "javascript:x()", "mailto:a@b.example", "https://"]) {
    assert.equal(helpLink(nothing, pages), undefined, nothing);
  }
});

test("a button group joins its buttons in a .segmented stack, a divider between each two", async () => {
  const host = fresh();
  const [picked] = signal("wide");
  const opened = openWindow({ title: "Group" }, () =>
    buttonGroup({ gap: 8 }, { label: "Day" }, { label: "Week", class: "x" }, { label: "Month", class: () => picked() }),
  );
  host.streams[0].part({ kind: "opened", window: 1, width: 300, height: 200 });
  await opened;
  await tick();
  const creates = host
    .commits()
    .flat()
    .filter((op) => op.op === "create") as { type: string; props: Record<string, unknown> }[];
  // (Made children first; the last button's class follows a signal, so it's set after.)
  const classes = creates.map((op) => `${op.type} ${op.props.class ?? ""}`.trim());
  assert.deepEqual(classes.toSorted(), [
    "button",
    "button segment segment-first",
    "button segment x",
    "hstack",
    "hstack segmented",
    "rect segment-divider",
    "rect segment-divider",
  ]);
  assert.ok(JSON.stringify(host.commits()).includes("segment segment-last wide"), "the last one's class, with its own");
  assert.equal(creates.at(-1)?.props.gap, 8, "where it's placed goes on the outer stack");
});

test("details open and close by their row or chevron, one at a time when they share a name", async () => {
  const host = fresh();
  const [one, setOne] = signal(false);
  const [second, setSecond] = signal(false);
  const heard: string[] = [];
  const section = (text: string, more: { open?: () => boolean } = {}) =>
    details(
      { summary: text, name: () => (one() ? "sections" : undefined), onToggle: (o) => heard.push(`${text} ${o}`), ...more },
      label({ text: `in ${text}` }),
    );
  const opened = openWindow({ title: "Details" }, () =>
    vstack({}, section("A"), section("B", { open: second }), section("C")),
  );
  host.streams[0].part({ kind: "opened", window: 1, width: 300, height: 200 });
  await opened;
  await tick();
  type Op = { op: string; id: number; type: string; child: number; parent: number; props: Record<string, unknown>; events: string[] };
  const ops = () => host.commits().flat() as unknown as Op[];
  const parent = (id: number) => ops().find((op) => op.op === "insert" && op.child === id)!.parent;
  const text = (t: string) => ops().find((op) => op.op === "create" && op.props.text === t)!.id;
  // A summary's label is in the row that's clicked; a body's is in the stack that hides.
  const click = (t: string) => host.streams[0].part({ kind: "event", node: parent(text(t)), event: "click", value: null });
  const shown = (t: string) => {
    const body = parent(text(`in ${t}`));
    return ops().findLast((op) => op.op === "set" && op.id === body && "hidden" in op.props)!.props.hidden === false;
  };
  const open = () => ["A", "B", "C"].filter(shown).join("");

  assert.equal(open(), "", "closed at first");
  click("A");
  click("C");
  await tick();
  assert.equal(open(), "AC", "with no name, each is its own");
  const chevron = ops().find((op) => op.op === "insert" && op.parent === parent(text("A")))!.child;
  assert.equal(ops().find((op) => op.op === "create" && op.id === chevron)!.props.class, "disclosure");
  assert.equal(ops().findLast((op) => op.op === "set" && op.id === chevron)!.props.icon, "$disclosure-icon-open", "the icon the style sheet chooses for it");
  setOne(true);
  await tick();
  assert.equal(open(), "A", "named alike, the first open stays");
  setSecond(true);
  await tick();
  assert.equal(open(), "B", "opening one by its prop closes the others");
  host.streams[0].part({ kind: "event", node: chevron, event: "click", value: null });
  await tick();
  assert.equal(open(), "A", "and so does a click, on the chevron too");
  assert.deepEqual(heard, ["A true", "C true", "C false", "A false", "B false", "A true"]);
});

test("the colour picker offers named colours, and cancelling puts back what it was opened on", async () => {
  const host = fresh();
  const heard: string[] = [];
  let picker!: ReturnType<typeof colorPicker>;
  const opened = openWindow({ title: "Colours" }, () => {
    picker = colorPicker({
      named: { title: "Theme", colors: () => [{ name: "--accent", color: "#ff0000", value: "var(--accent)" }, { name: "--text", color: "#000000", value: "var(--text)" }] },
    });
    return vstack({}, picker.node);
  });
  host.streams[0].part({ kind: "opened", window: 1, width: 300, height: 400 });
  await opened;
  await tick();
  type Op = { op: string; id: number; type: string; props: Record<string, unknown> };
  const ops = () => host.commits().flat() as unknown as Op[];
  const list = ops().find((op) => op.op === "create" && op.type === "vlist")!.id;
  const button = (text: string) => ops().find((op) => op.op === "create" && op.props.label === text)!.id;
  const selected = () => ops().findLast((op) => op.id === list && "selected" in op.props)!.props.selected;
  const send = async (node: number, event: string, value: unknown) => {
    host.streams[0].part({ kind: "event", node, event, value });
    await tick();
  };

  picker.open("#000000", (c) => heard.push(c), { value: "var(--text)", onCancel: () => heard.push("cancelled") });
  await tick();
  assert.deepEqual(selected(), [[1, 1]], "it opens on the named colour it is");
  await send(button("Cancel"), "click", null);
  assert.equal(heard.length, 0, "nothing changed, so there's nothing to put back");

  picker.open("#000000", (c) => heard.push(c), { value: "var(--text)", onCancel: () => heard.push("cancelled") });
  await tick();
  await send(list, "selection", [[0, 0]]);
  await send(button("Cancel"), "click", null);
  assert.deepEqual(heard, ["var(--accent)", "cancelled"]);

  // Without onCancel, what it was opened with is chosen again.
  heard.splice(0);
  picker.open("#000000", (c) => heard.push(c), { value: "var(--text)" });
  await tick();
  await send(list, "selection", [[0, 0]]);
  await send(button("Cancel"), "click", null);
  assert.deepEqual(heard, ["var(--accent)", "var(--text)"]);
});

test("the colour picker takes any CSS colour, and says it in its model or in hex", async () => {
  for (const format of ["css", "hex"] as const) {
    const host = fresh();
    const heard: string[] = [];
    let picker!: ReturnType<typeof colorPicker>;
    const opened = openWindow({ title: "Colours" }, () => {
      picker = colorPicker({ format, palettes: () => [{ name: "Mine", colors: [{ color: "hsl(120 100% 25%)", name: "Leaf" }, { color: "#ff0000" }] }] });
      return vstack({}, picker.node);
    });
    host.streams[0].part({ kind: "opened", window: 1, width: 500, height: 600 });
    await opened;
    await tick();
    type Op = { op: string; id: number; type: string; props: Record<string, unknown> };
    const ops = () => host.commits().flat() as unknown as Op[];
    const send = async (node: number, event: string, value: unknown) => {
      host.streams[0].part({ kind: "event", node, event, value });
      await tick();
    };
    const field = ops().find((op) => op.op === "create" && op.type === "text_field")!.id;
    const text = () => ops().findLast((op) => op.id === field && "value" in op.props)!.props.value;
    const button = (label: string) => ops().findLast((op) => op.props?.label === label)!.id;

    picker.open("oklch(70% 0.1 150)", (c) => heard.push(c));
    await tick();
    assert.equal(text(), "oklch(70% 0.1 150)", "it opens in the form it's given");
    assert.deepEqual(heard, []);

    await send(field, "change", "lab(50% 40 ");
    assert.deepEqual(heard, [], "not a colour yet");
    await send(field, "change", "lab(50% 40 20)");
    assert.equal(heard.pop(), format === "css" ? "lab(50% 40 20)" : cssToHex("lab(50% 40 20)"));

    // A slider: the third is Lab's second channel's, after the lightness.
    const sliders = ops().filter((op) => op.op === "create" && op.type === "slider").slice(-3);
    const prop = (name: string) => ops().findLast((op) => op.id === sliders[1]!.id && name in op.props)?.props[name];
    assert.deepEqual([prop("min"), prop("max")], [-125, 125]);
    await send(sliders[1]!.id, "change", 0);
    assert.equal(heard.pop(), format === "css" ? "lab(50% 0 20)" : cssToHex("lab(50% 0 20)"));

    await send(button("Palettes"), "click", null);
    await send(ops().findLast((op) => op.op === "create" && op.type === "vlist")!.id, "range", [0, 1]);
    await send(button("Leaf"), "click", null);
    assert.equal(heard.pop(), format === "css" ? "hsl(120 100% 25%)" : "#008000");
    assert.equal(text(), "hsl(120 100% 25%)", "and the sliders follow");

    await send(button("Cancel"), "click", null);
    assert.equal(heard.pop(), format === "css" ? "oklch(70% 0.1 150)" : cssToHex("oklch(70% 0.1 150)"));
  }
});

test("a number field hears each step of a drag", async () => {
  const host = fresh();
  const heard: string[] = [];
  const opened = openWindow({ title: "Size" }, () => textField({ value: "12px", scrub: { min: 0, step: 2 }, onScrub: (v) => heard.push(v) }));
  host.streams[0].part({ kind: "opened", window: 1, width: 300, height: 200 });
  await opened;
  await tick();
  type Op = { op: string; id: number; type: string; props: Record<string, unknown>; events: string[] };
  const field = (host.commits().flat() as unknown as Op[]).find((op) => op.type === "text_field")!;
  assert.deepEqual(field.props.scrub, { min: 0, step: 2 });
  assert.ok(JSON.stringify(host.commits()).includes('"scrub"'));
  host.streams[0].part({ kind: "event", node: field.id, event: "scrub", value: "14px" });
  assert.deepEqual(heard, ["14px"]);
});

test("a style that follows a signal restyles the window as it changes", async () => {
  const host = fresh();
  host.answer = (_to, method) =>
    method === "set_style" ? { errors: [{ line: 1, col: 1, message: "a mistake" }] } : null;
  const [tight, setTight] = signal(false);
  const opened = openWindow(
    { title: "Spacing", style: () => (tight() ? ":root { --control-pad-x: 4px }" : "") },
    () => label({ text: "hi" }),
  );
  const s = host.streams[0];
  assert.equal((s.params as { style?: string }).style, "", "it opens with the first sheet");
  s.part({ kind: "opened", window: 3, width: 300, height: 200 });
  const win = await opened;
  await tick();
  const sets = () => host.requests.filter((r) => r.method === "set_style").map((r) => r.params);
  assert.deepEqual(sets(), [], "nothing sent until it changes");
  setTight(true);
  await tick();
  assert.deepEqual(sets(), [{ window: 3, style: ":root { --control-pad-x: 4px }" }]);
  setTight(true);
  await tick();
  assert.equal(sets().length, 1, "the same sheet isn't sent again");
  assert.deepEqual(await win.setStyle(null), [{ line: 1, col: 1, message: "a mistake" }], "its mistakes");
  assert.deepEqual(sets().at(-1), { window: 3, style: null });
});

test("spelling asks spelld, and gives positions for slice", async () => {
  const host = fresh();
  const text = "\u{1F600} I beleive you";
  host.answer = (_to, method) =>
    ({ check: { misspellings: [[{ start: 5, end: 12 }]] }, suggest: { suggestions: ["believe"] }, words: { words: ["Moxon"] }, languages: { languages: ["en-US"] } })[
      method
    ] ?? null;
  assert.deepEqual(await spelling.languages(), ["en-US"]);
  const [wrong] = await spelling.check("en-US", [text]);
  const word = text.slice(wrong![0]!.start, wrong![0]!.end);
  assert.equal(word, "beleive");
  assert.deepEqual(await spelling.suggest("en-US", word), ["believe"]);
  await spelling.learn("Moxon");
  await spelling.forget("Mxon");
  assert.deepEqual(await spelling.words(), ["Moxon"]);
  assert.deepEqual(host.requests, [
    { to: "spell", method: "languages", params: {} },
    { to: "spell", method: "check", params: { language: "en-US", texts: [text] } },
    { to: "spell", method: "suggest", params: { language: "en-US", word: "beleive" } },
    { to: "spell", method: "learn", params: { word: "Moxon" } },
    { to: "spell", method: "forget", params: { word: "Mxon" } },
    { to: "spell", method: "words", params: {} },
  ]);
});

test("wakeups set, cancel and list through sched, and onWake hears each as it comes due", async () => {
  const host = fresh();
  host.answer = (_to, method) => (method === "list" ? { wakeups: [{ key: "alarm:1", at: 5 }] } : null);
  await wakeups.set("alarm:1", 5, { label: "Up" });
  await wakeups.set("timer:1", 9);
  await wakeups.cancel("timer:1");
  assert.deepEqual(await wakeups.list(), [{ key: "alarm:1", at: 5 }]);
  assert.deepEqual(host.requests, [
    { to: "sched", method: "set", params: { key: "alarm:1", at: 5, note: { label: "Up" } } },
    { to: "sched", method: "set", params: { key: "timer:1", at: 9 } },
    { to: "sched", method: "cancel", params: { key: "timer:1" } },
    { to: "sched", method: "list", params: {} },
  ]);
  const heard: string[] = [];
  const stop = wakeups.onWake((w) => heard.push(w.key));
  const s = host.streams[0]!;
  assert.deepEqual([s.to, s.method], ["sched", "wakeups"]);
  s.part({ key: "alarm:1", at: 5 });
  assert.deepEqual(heard, ["alarm:1"]);
  stop();
  assert.equal(s.cancelled, true);
});

test("remote opens files through the remote service and follows a document's status", async () => {
  const host = fresh();
  host.answer = (_to, method) =>
    method === "open" ? { doc: "d1" } : method === "theirs" ? { text: "theirs" } : method === "servers" ? { servers: [] } : null;
  assert.equal(await remote.open("s1", "src/main.rs"), "d1");
  assert.equal(await remote.theirs("d1"), "theirs");
  await remote.resolve("d1", "mine");
  await remote.list("s1");
  await remote.probe("box.local", 2222);
  assert.deepEqual(await remote.servers(), []);
  assert.deepEqual(host.requests, [
    { to: "remote", method: "open", params: { server: "s1", path: "src/main.rs" } },
    { to: "remote", method: "theirs", params: { doc: "d1" } },
    { to: "remote", method: "resolve", params: { doc: "d1", keep: "mine" } },
    { to: "remote", method: "list", params: { server: "s1" } },
    { to: "remote", method: "probe", params: { host: "box.local", port: 2222 } },
    { to: "remote", method: "servers", params: {} },
  ]);
  const states: string[] = [];
  const stop = remote.onStatus("d1", (s) => states.push(s.state));
  const s = host.streams[0]!;
  assert.deepEqual([s.to, s.method, s.params], ["remote", "status", { doc: "d1" }]);
  s.part({ state: "saving" });
  s.part({ state: "saved" });
  assert.deepEqual(states, ["saving", "saved"]);
  stop();
  assert.equal(s.cancelled, true);
});

test("widgetHost opens a widget window per placed widget, keeps where it's moved, and removes it", async () => {
  const host = fresh();
  (host as unknown as { app: string }).app = "org.example.clocks";
  host.answer = (_to, method) => (method === "delete" ? { change_set: 7 } : null);
  const built: string[] = [];
  widgetHost({
    kinds: {
      clock: { name: "Clock", width: 200, height: 80, build: (w) => (built.push(w.id), label({ text: "9:41" })) },
    },
  });
  const watch = host.streams[0];
  assert.deepEqual([watch.to, watch.method, watch.params], ["db", "watch", { type: "Widget", where: { app: "org.example.clocks" }, limit: 500 }]);
  const placed = (id: string, data: Record<string, unknown>): Doc => ({ id, type: "Widget", created: 1, updated: 1, data });
  watch.part({ kind: "initial", docs: [placed("w1", { app: "org.example.clocks", kind: "clock", x: 40, y: 60 }), placed("w2", { kind: "gone" })] });
  const opens = () => host.streams.filter((s) => s.method === "open_window");
  assert.equal(opens().length, 1, "a kind the app doesn't have is left out");
  const s = opens()[0];
  assert.deepEqual(s.params, { title: "Clock", width: 200, height: 80, app: "org.example.clocks", widget: true, x: 40, y: 60 });
  s.part({ kind: "opened", window: 5, width: 200, height: 80 });
  await tick();
  assert.deepEqual(built, ["w1"]);
  const updates = () => host.requests.filter((r) => r.method === "update").map((r) => r.params);
  s.part({ kind: "moved", x: 40, y: 60 });
  assert.deepEqual(updates(), [], "where it is already");
  s.part({ kind: "moved", x: 300, y: 120 });
  assert.deepEqual(updates(), [{ id: "w1", patch: { x: 300, y: 120 } }]);
  // Its right-click menu removes it; it closes when its document goes.
  const menuNode = host
    .commits()[0]
    .find((op) => op.op === "set" && JSON.stringify(op.props.context_menu) === '["Remove Widget"]') as { id: number };
  s.part({ kind: "event", node: menuNode.id, event: "context", value: "Remove Widget" });
  assert.deepEqual(host.requests.filter((r) => r.method === "delete").map((r) => r.params), [{ id: "w1" }]);
  assert.ok(!s.cancelled);
  watch.part({ kind: "diff", added: [], changed: [], removed: ["w1"] });
  await tick();
  assert.ok(s.cancelled, "closed");
});

test("a window fills the screen when it asks, and hears of it and of the pointer", async () => {
  const host = fresh();
  host.answer = (_to, method) => (method === "full_screen" ? { full_screen: true } : null);
  const heard: string[] = [];
  const opening = openWindow(
    { title: "Film", onFullScreen: (on) => heard.push(`full ${on}`), onPointer: (shown) => heard.push(`pointer ${shown}`) },
    () => label({ text: "Film" }),
  );
  const s = host.streams[0]!;
  s.part({ kind: "opened", window: 5, width: 200, height: 80 });
  const w = await opening;
  assert.equal(await w.setFullScreen(true), true);
  assert.deepEqual(host.requests.filter((r) => r.method === "full_screen").map((r) => r.params), [{ window: 5, on: true }]);
  s.part({ kind: "fullscreen", on: true });
  s.part({ kind: "pointer", shown: false });
  s.part({ kind: "pointer", shown: true });
  s.part({ kind: "fullscreen", on: false });
  assert.deepEqual(heard, ["full true", "pointer false", "pointer true", "full false"]);
});

test("a widget's tick lands on the boundary, in local time for minutes", () => {
  const at = new Date(2026, 11, 18, 9, 41, 30, 250).getTime();
  assert.equal(nextBoundary(at, 60_000), new Date(2026, 11, 18, 9, 42).getTime());
  assert.equal(nextBoundary(at, 1000), new Date(2026, 11, 18, 9, 41, 31).getTime());
  assert.equal(nextBoundary(at, 3600_000), new Date(2026, 11, 18, 10, 0).getTime());
});
