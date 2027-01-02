import assert from "node:assert/strict";
import { test } from "node:test";
import { thumbs } from "../src/thumbs.ts";

type Got = Readonly<Record<string, string | null>>;

function setup() {
  let got: Got = {};
  const asked: string[] = [];
  const answers = new Map<string, { ok: (blob: string) => void; no: (e: Error) => void }>();
  const t = thumbs(
    (url) => {
      asked.push(url);
      return new Promise((ok, no) => answers.set(url, { ok, no }));
    },
    [() => got, (next) => (got = next(got))],
  );
  const settle = () => new Promise((r) => setTimeout(r));
  return { t, asked, answers, settle };
}

test("pictures are fetched a few at a time, each once", async () => {
  const { t, asked, answers, settle } = setup();
  t.want(["a", "b", "", "a", "c", "d", "e"]);
  assert.deepEqual(asked, ["a", "b", "c", "d"]);
  assert.equal(t.blob("a"), "", "coming");
  assert.equal(t.blob(""), null, "no address, no picture");
  answers.get("a")!.ok("blob-a");
  await settle();
  assert.equal(t.blob("a"), "blob-a");
  assert.deepEqual(asked, ["a", "b", "c", "d", "e"]);
  t.want(["a"]);
  assert.equal(asked.length, 5, "a refresh fetches nothing again");
});

test("one that failed is asked for at the next refresh, and one let go once more", async () => {
  const { t, asked, answers, settle } = setup();
  t.want(["a"]);
  answers.get("a")!.no(new Error("no network"));
  await settle();
  assert.equal(t.blob("a"), null);
  t.want(["a"]);
  answers.get("a")!.ok("blob-a");
  await settle();
  assert.equal(t.blob("a"), "blob-a");
  t.lost("a");
  assert.equal(t.blob("a"), "");
  answers.get("a")!.ok("blob-a");
  await settle();
  assert.equal(t.blob("a"), "blob-a");
  t.lost("a");
  assert.equal(t.blob("a"), null, "it can't be drawn");
  assert.equal(asked.length, 3);
});
