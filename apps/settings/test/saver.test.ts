import assert from "node:assert/strict";
import { test } from "node:test";

import { settingWriter } from "../src/saver.ts";

test("a slider's first drag makes one document, and ends on its last value", async () => {
  const docs = new Map<string, unknown>();
  let known: { id: string } | undefined;
  const save = settingWriter(
    () => known,
    async (id, value) => void docs.set(id, value),
    async (_key, value) => {
      await new Promise((r) => setTimeout(r, 5));
      const id = `doc${docs.size}`;
      docs.set(id, value);
      return { id };
    },
  );
  await Promise.all([1, 2, 3].map((v) => save("display.gamma", v)));
  assert.deepEqual([...docs], [["doc0", 3]]);
  known = { id: "doc0" };
  await save("display.gamma", 4);
  // Deleted from elsewhere: the next one is made anew.
  docs.clear();
  known = undefined;
  await save("display.gamma", 5);
  assert.deepEqual([...docs], [["doc0", 5]]);
});

test("a write that fails says so, and the next goes on", async () => {
  let fail = true;
  const save = settingWriter(
    () => undefined,
    async () => {},
    async () => {
      if (fail) throw new Error("no");
      return { id: "a" };
    },
  );
  await assert.rejects(save("k", 1), /no/);
  fail = false;
  await save("k", 2);
});
