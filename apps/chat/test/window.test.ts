// The Chat window itself, run whole against a fake app-host: a long
// conversation shows its newest messages first, and a change redoes one message.

import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";

// The SDK's source, and style sheets as their text, as app-host loads them.
const sdkUrl = new URL("../../../sdk/src/index.ts", import.meta.url).href;
registerHooks({
  resolve: (specifier, context, next) => next(specifier === "@idealos/sdk" ? sdkUrl : specifier, context),
  load: (url, context, next) => (url.endsWith(".css") ? { format: "module", source: 'export default ""', shortCircuit: true } : next(url, context)),
});

type Op = { op: string; id?: number; type?: string; props?: Record<string, unknown> };
type Query = { type: string; limit?: number; fields?: string[] };
type Watch = { q: Query; part: (p: unknown) => void; closed: boolean };

const settle = async () => {
  for (let i = 0; i < 6; i++) await new Promise((r) => setTimeout(r, 0));
};

const ALL = 100;
const conversation = (id: string, sent: number) => ({
  id,
  type: "Conversation",
  created: 1,
  updated: 1,
  data: { remoteId: id, name: id, kind: "direct", network: "imessage", members: [], lastMessage: { text: "Hi", sender: "Ada", sent }, unread: 0, readUpTo: 1e6 },
});
const message = (i: number, more: Record<string, unknown> = {}) => ({
  id: `m${i}`,
  type: "Message",
  created: 1,
  updated: 1,
  data: { conversation: { $link: "ada" }, sender: { id: "ada", name: "Ada" }, text: `Message ${i}`, sent: i * 1000, ...more },
});

test("a long conversation shows its newest messages, older ones as it's scrolled up, and redoes only what changed", async () => {
  let ops: Op[] = [];
  const watches: Watch[] = [];
  let tell: (event: unknown) => void = () => assert.fail("no window was opened");
  const host = {
    async request(_to: string, method: string, params: { ops?: Op[] }) {
      if (method === "commit") ops.push(...(params.ops ?? []));
      return { id: "x", change_set: 1 };
    },
    stream(to: string, method: string, q: Query, part: (p: unknown) => void) {
      if (method === "open_window") {
        tell = part;
        queueMicrotask(() => part({ kind: "opened", window: 1, width: 1120, height: 740 }));
      }
      const w: Watch = { q, part, closed: false };
      if (to === "db") watches.push(w);
      if (to === "db" && q.type !== "Message") queueMicrotask(() => part({ kind: "initial", docs: q.type === "Conversation" ? [conversation("ada", 2000), conversation("ben", 1000)] : [] }));
      return () => void (w.closed = true);
    },
    exit() {},
  };
  Object.assign(globalThis, { __idealos: host, __IDEALOS_ASSETS__: {} });
  // By URL: main.ts is typed for the app's runtime, not Node's.
  await import(new URL("../src/main.ts", import.meta.url).href);
  await settle();

  const timelines = () => watches.filter((w) => w.q.type === "Message" && w.q.fields?.includes("text"));
  const texts = () => ops.filter((op) => /^Message \d+$/.test(String(op.props?.text))).map((op) => op.props!.text);
  const scrolls = (prop: string) => ops.filter((op) => op.op === "set" && op.props && prop in op.props).length;
  const newest = (limit: number, last = ALL) => Array.from({ length: Math.min(limit, last) }, (_, i) => message(last - i));

  const list = ops.filter((op) => op.type === "vlist")[1];
  tell({ kind: "event", node: list.id, event: "selection", value: [[0, 0]] });
  await settle();
  const first = timelines()[0];
  assert.equal(first.q.limit, 40);
  const view = ops.find((op) => op.type === "scroll" && op.props?.near_top === true);
  assert.ok(view, "the timeline hears when it's near its top");
  const nearTop = async () => {
    ops = [];
    tell({ kind: "event", node: view.id, event: "near_top", value: null });
    await settle();
  };
  await nearTop();
  assert.equal(timelines().length, 1, "nothing older is asked for before the newest are here");
  first.part({ kind: "initial", docs: newest(40) });
  await settle();
  assert.equal(texts().length, 40);
  assert.equal(scrolls("scroll_to_y"), 1, "at the newest");

  // One message changing, or another conversation, leaves the rest alone.
  ops = [];
  first.part({ kind: "diff", added: [], changed: [{ ...message(90, { text: "Message 9000" }), updated: 2 }], removed: [] });
  await settle();
  assert.deepEqual(texts(), ["Message 9000"]);
  assert.equal(ops.length, 1);

  // Near the top: more are asked for, once, and added with the place held.
  await nearTop();
  await nearTop();
  assert.equal(timelines().length, 2);
  const second = timelines()[1];
  assert.equal(second.q.limit, 80);
  assert.equal(first.closed, false, "the first goes on until the longer one is here");
  second.part({ kind: "initial", docs: newest(80) });
  await settle();
  assert.equal(texts().length, 41, "the 40 older ones, and the one put back as it was");
  assert.equal(scrolls("scroll_hold"), 1);
  assert.equal(scrolls("scroll_to_y"), 0, "not sent back to the newest");
  assert.equal(first.closed, true);

  // A new message: to the newest again.
  ops = [];
  second.part({ kind: "diff", added: [message(101)], changed: [], removed: ["m21"], order: newest(80, 101).map((d) => d.id) });
  await settle();
  assert.deepEqual(texts(), ["Message 101"]);
  assert.equal(scrolls("scroll_to_y"), 1);

  // Until there are no more.
  await nearTop();
  assert.equal(timelines()[2].q.limit, 120);
  timelines()[2].part({ kind: "initial", docs: newest(120, 101) });
  await settle();
  await nearTop();
  assert.equal(timelines().length, 3, "all 101 are here");
  tell({ kind: "close" });
});
