import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";

// (The bundler finds the SDK by its name; Node is told where it is.)
const SDK = new URL("../../../sdk/src/index.ts", import.meta.url).href;
registerHooks({ resolve: (name, context, next) => (name === "@idealos/sdk" ? { url: SDK, shortCircuit: true } : next(name, context)) });
const { effect, signal } = await import("../../../sdk/src/index.ts");
const { inPieces } = await import("../src/pieces.ts");

const wait = (ms: number) => new Promise((done) => setTimeout(done, ms));
const names = (from: number, to: number) => Array.from({ length: to - from }, (_, i) => `p${from + i}`);

/** Pieces that take `ms` each to make, and the order they were made in. */
function slow(first: string[], ms: number) {
  const [wanted, want] = signal(first);
  const pieces = inPieces(wanted);
  const order: string[] = [];
  effect(() => {
    for (const p of wanted()) {
      if (!pieces.made(p) || order.includes(p)) continue;
      order.push(p);
      for (const until = performance.now() + ms; performance.now() < until; );
    }
  });
  return { pieces, order, want };
}

test("pieces are made in order, the first alone, with pauses and how far it's got", async () => {
  const { pieces, order } = slow(names(0, 12), 20);
  await Promise.resolve();
  assert.deepEqual(order, ["p0"]);
  assert.ok(pieces.progress()! > 0 && pieces.progress()! < 0.2);
  // The window answers in between.
  await wait(30);
  assert.ok(order.length > 1 && order.length < 12, `${order.length} made`);
  while (order.length < 12) await wait(10);
  assert.deepEqual(order, names(0, 12));
  assert.equal(pieces.progress(), null);
});

test("what's no longer wanted isn't made, and what still is stays", async () => {
  const { pieces, order, want } = slow(names(0, 40), 20);
  await wait(60);
  const kept = order.length;
  want([...names(0, 2), "other"]);
  await wait(60);
  assert.deepEqual(order.slice(kept), ["other"]);
  assert.deepEqual([...names(0, 3), "other"].map((p) => pieces.made(p)), [true, true, false, true]);
  // So few are no wait worth showing.
  assert.equal(pieces.progress(), null);
});
