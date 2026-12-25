// Where games are saved, against a fake database: each in a document of its own,
// with the one before it erased once the new one is there.

import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";

const sdkUrl = new URL("../../../sdk/src/index.ts", import.meta.url).href;
registerHooks({ resolve: (specifier, context, next) => next(specifier === "@idealos/sdk" ? sdkUrl : specifier, context) });

const settle = async () => {
  for (let i = 0; i < 20; i++) await new Promise((r) => setTimeout(r, 0));
};

test("each game has a document of its own, and older ones go once it's saved", async () => {
  const game = (seed: number) => ({ game: "klondike", variant: "draw1", seed, steps: [], undone: [], played: false, won: false });
  const docs = new Map<string, Record<string, unknown>>([["newest", game(7)], ["stray", game(3)]]);
  const calls: string[] = [];
  let failing = false;
  const host = {
    async request(to: string, method: string, p: { type?: string; id?: string; ids?: string[]; data?: Record<string, unknown>; patch?: Record<string, unknown> }) {
      assert.equal(to, "db");
      if (method === "query") {
        return { docs: p.type === "CardGame" ? [...docs].map(([id, data]) => ({ id, type: "CardGame", created: 1, updated: 1, data })) : [] };
      }
      if (p.type === "CardStats" || p.id === "stats") return { id: "stats", type: "CardStats", created: 1, updated: 1, data: {} };
      if (method === "create") {
        const id = `new${docs.size}${calls.length}`;
        docs.set(id, p.data!);
        calls.push("create");
        return { id, type: p.type, created: 1, updated: 1, data: p.data };
      }
      if (method === "update") {
        assert.ok(docs.has(p.id!), "it's still there");
        docs.set(p.id!, { ...docs.get(p.id!), ...p.patch });
        calls.push("update");
        return { id: p.id, type: "CardGame", created: 1, updated: 2, data: docs.get(p.id!) };
      }
      assert.equal(method, "erase");
      calls.push(`erase ${p.ids!.length}`);
      if (failing) throw new Error("busy");
      for (const id of p.ids!) docs.delete(id);
      return { docs: p.ids!.length, bytes: 0, blobs: 0, blob_bytes: 0 };
    },
    stream: () => () => {},
    exit() {},
  };
  Object.assign(globalThis, { __idealos: host });
  const { openStore } = await import(new URL("../src/store.ts", import.meta.url).href);
  const { session, dispatch, problem } = await openStore();
  await settle();
  assert.equal(session().seed, 7, "the newest is gone on with");
  assert.deepEqual(calls, [], "nothing is saved until something changes");

  dispatch({ type: "deal" });
  await settle();
  assert.deepEqual(calls.splice(0), ["create", "erase 2"]);
  assert.deepEqual([...docs.values()].map((d) => [d.seed, d.steps]), [[7, ["stock"]]]);
  dispatch({ type: "deal" });
  await settle();
  assert.deepEqual(calls.splice(0), ["update"]);

  // A document that can't be erased yet isn't a game that can't be saved.
  failing = true;
  dispatch({ type: "new", seed: 8 });
  await settle();
  assert.deepEqual(calls.splice(0), ["create", "erase 1"]);
  assert.equal(problem(), "");
  failing = false;
  dispatch({ type: "deal" });
  await settle();
  assert.deepEqual(calls.splice(0), ["update", "erase 1"]);
  assert.deepEqual([...docs.values()].map((d) => [d.seed, d.steps]), [[8, ["stock"]]]);
});
