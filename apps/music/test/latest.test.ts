// One send in flight at a time, ending on the last value.

import assert from "node:assert/strict";
import { test } from "node:test";

import { latestOnly } from "../src/latest.ts";

/** A send that records each value and is answered when the test says. */
function controlled() {
  const sent: number[] = [];
  const answers: Array<(ok: boolean) => void> = [];
  const send = (v: number) => {
    sent.push(v);
    return new Promise<void>((done, fail) => answers.push((ok) => (ok ? done() : fail(new Error("no")))));
  };
  const answer = async (ok = true) => {
    answers.shift()!(ok);
    await new Promise((r) => setTimeout(r, 0));
  };
  return { sent, send, answer };
}

test("a drag sends the first value, then only the last", async () => {
  const c = controlled();
  const set = latestOnly(c.send);
  for (const v of [0.1, 0.2, 0.3, 0.4]) set(v);
  assert.deepEqual(c.sent, [0.1], "one in flight");
  await c.answer();
  assert.deepEqual(c.sent, [0.1, 0.4], "then the latest, skipping the ones between");
  await c.answer();
  assert.deepEqual(c.sent, [0.1, 0.4]);
  set(0.5);
  assert.deepEqual(c.sent, [0.1, 0.4, 0.5], "idle again: sent at once");
});

test("a failed send doesn't stop the next", async () => {
  const c = controlled();
  const set = latestOnly(c.send);
  set(1);
  set(2);
  await c.answer(false);
  assert.deepEqual(c.sent, [1, 2]);
});
