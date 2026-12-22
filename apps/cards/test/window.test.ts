// The Cards window itself, run whole against a fake app-host: its title names
// the game on the table, and the table's green isn't sized by the app.

import assert from "node:assert/strict";
import { readdirSync } from "node:fs";
import { registerHooks } from "node:module";
import { test } from "node:test";

// The SDK's source, and style sheets as their text, as app-host loads them.
const sdkUrl = new URL("../../../sdk/src/index.ts", import.meta.url).href;
registerHooks({
  resolve: (specifier, context, next) => next(specifier === "@idealos/sdk" ? sdkUrl : specifier, context),
  load: (url, context, next) => (url.endsWith(".css") ? { format: "module", source: 'export default ""', shortCircuit: true } : next(url, context)),
});

type Op = { op: string; id?: number; type?: string; parent?: number; child?: number; props?: Record<string, unknown>; events?: string[] };

const settle = async () => {
  for (let i = 0; i < 4; i++) await new Promise((r) => setTimeout(r, 0));
};

test("the title names the saved game, then the one New Game deals; the green fills the table", async () => {
  const ops: Op[] = [];
  let title: unknown;
  let tell: (event: unknown) => void = () => assert.fail("no window was opened");
  const saved = { game: "freecell", variant: "", seed: 7, steps: [], undone: [], played: false, won: false };
  const host = {
    async request(to: string, method: string, params: { type?: string; ops?: Op[] }) {
      if (method === "commit") ops.push(...(params.ops ?? []));
      if (to !== "db") return null;
      if (method === "query") return { docs: params.type === "CardGame" ? [{ id: "g", type: "CardGame", created: 1, updated: 1, data: saved }] : [] };
      return { id: "x", change_set: 1 };
    },
    stream(_to: string, method: string, params: { title?: string }, part: (p: unknown) => void) {
      if (method === "open_window") {
        title = params.title;
        tell = part;
        queueMicrotask(() => part({ kind: "opened", window: 1, width: 1080, height: 620 }));
      }
      return () => {};
    },
    exit() {},
  };
  const files = readdirSync(new URL("../assets/", import.meta.url));
  Object.assign(globalThis, { __idealos: host, __IDEALOS_ASSETS__: Object.fromEntries(files.map((f) => [f, f])) });
  // By URL: main.ts is typed for the app's runtime, not Node's.
  await import(new URL("../src/main.ts", import.meta.url).href);
  await settle();
  assert.equal(title, "Cards - FreeCell");

  // The toolbar has a set height and the table grows into the rest, its green its
  // own background: nothing's left over, at any size, and nothing to send on a resize.
  const created = (match: (op: Op) => boolean) => ops.filter((op) => op.op === "create" && match(op));
  const [table] = created((op) => op.props?.class === "felt");
  assert.ok(table, "the table has the green's class");
  assert.equal(table.props?.grow, 1);
  assert.ok(!("w" in table.props!) && !("h" in table.props!));
  assert.equal(created((op) => op.type === "toolbar")[0]?.props?.h, 44);

  // New Game, with Klondike (the first in the list) chosen by double-click.
  tell({ kind: "event", node: 1, event: "action", value: { id: "new-document" } });
  await settle();
  const list = created((op) => op.type === "vlist")[0];
  tell({ kind: "event", node: list.id, event: "activate", value: 0 });
  await settle();
  const titles = ops.filter((op) => op.op === "set" && op.id === 1 && "title" in op.props!).map((op) => op.props!.title);
  assert.deepEqual(titles, ["Cards - Klondike"]);
  tell({ kind: "close" });
});
