import assert from "node:assert/strict";
import { test } from "node:test";

import { gate } from "../src/ready.ts";

test("an address opened before the page is ready waits for it (#664)", () => {
  const sent: string[] = [];
  let fire = () => {};
  const g = gate((u) => sent.push(u), 5000, ((f: () => void) => (fire = f)) as unknown as typeof setTimeout);
  g.send("https://accounts.google.com/a");
  g.send("https://accounts.google.com/b");
  assert.deepEqual(sent, [], "nothing goes before the page says anything");
  g.ready();
  assert.deepEqual(sent, ["https://accounts.google.com/b"], "the last one goes, once");
  g.send("https://example.com/");
  assert.deepEqual(sent, ["https://accounts.google.com/b", "https://example.com/"], "then straight away");
  fire();
  assert.equal(sent.length, 2, "the fallback does nothing more");
});

test("a page that never says anything still gets the address after the fallback", () => {
  const sent: string[] = [];
  let fire = () => {};
  const g = gate((u) => sent.push(u), 5000, ((f: () => void) => (fire = f)) as unknown as typeof setTimeout);
  g.send("https://example.com/");
  fire();
  assert.deepEqual(sent, ["https://example.com/"]);
});
