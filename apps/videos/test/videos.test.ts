import assert from "node:assert/strict";
import { test } from "node:test";

import type { Doc } from "@idealos/sdk";
import { clipOf, clock, details, fitted, frameAt, keyAction, newestFirst, seeker, videoCount } from "../src/videos.ts";

const doc = (id: string, data: Record<string, unknown>) => ({ id, type: "Video", data }) as unknown as Doc;
const none = { ctrl: false, alt: false, logo: false };

test("a Video document is a clip, its odd fields left out", () => {
  const c = clipOf(
    doc("v1", {
      title: "Beach day",
      poster: { $blob: "abc" },
      duration: 61.5,
      width: 1920,
      height: 1080,
      source: { imported: 5, path: "a.mp4" },
    }),
  );
  assert.deepEqual(c, { id: "v1", title: "Beach day", poster: "abc", duration: 61.5, width: 1920, height: 1080, imported: 5 });
  assert.deepEqual(clipOf(doc("v2", { title: "", poster: { $blob: "" }, duration: -1, width: 0, height: 5 })), {
    id: "v2",
    title: "Untitled",
  });
});

test("the library is the latest imported first, then by title", () => {
  const clips = [
    { id: "a", title: "Zoo", imported: 1 },
    { id: "b", title: "Apple", imported: 1 },
    { id: "c", title: "New", imported: 9 },
    { id: "d", title: "Made by hand" },
  ];
  assert.deepEqual(newestFirst(clips).map((c) => c.id), ["c", "b", "a", "d"]);
});

test("times read as clocks, and a clip's line as length and size", () => {
  assert.equal(clock(0), "0:00");
  assert.equal(clock(5.9), "0:05");
  assert.equal(clock(754), "12:34");
  assert.equal(clock(3723), "1:02:03");
  assert.equal(clock(Number.NaN), "0:00");
  assert.equal(details({ id: "x", title: "x", duration: 60, width: 1920, height: 1080 }), "1:00 · 1920×1080");
  assert.equal(details({ id: "x", title: "x" }), "");
  assert.deepEqual([videoCount(0), videoCount(1), videoCount(3)], ["No videos", "1 video", "3 videos"]);
});

test("the picture fits its box in its own shape, and a time is a frame within it", () => {
  assert.deepEqual(fitted(1000, 632, 1920, 1080), { w: 1000, h: 563 });
  assert.deepEqual(fitted(1000, 400, 1920, 1080), { w: 711, h: 400 });
  assert.deepEqual(fitted(0, 0, 1920, 1080), { w: 1, h: 1 });
  assert.equal(frameAt(2, 30, 600), 60);
  assert.equal(frameAt(-3, 30, 600), 0);
  assert.equal(frameAt(999, 30, 600), 599);
});

test("the player's keys, and none with a modifier held", () => {
  assert.deepEqual(keyAction(" ", none), { kind: "toggle" });
  assert.deepEqual(keyAction("k", none), { kind: "toggle" });
  assert.deepEqual(keyAction("j", none), { kind: "skip", by: -10 });
  assert.deepEqual(keyAction("l", none), { kind: "skip", by: 10 });
  assert.deepEqual(keyAction("Home", none), { kind: "start" });
  assert.equal(keyAction("ArrowLeft", none), null, "the slider's");
  assert.equal(keyAction("k", { ...none, logo: true }), null);
});

test("seeks go one at a time, the latest one waiting replacing the rest", async () => {
  const sent: number[] = [];
  const done: (() => void)[] = [];
  const seek = seeker((frame) => {
    sent.push(frame);
    return new Promise<void>((r) => done.push(r));
  });
  seek(10);
  seek(20);
  seek(30);
  assert.deepEqual(sent, [10], "one on its way");
  done.shift()!();
  await new Promise((r) => setTimeout(r, 0));
  assert.deepEqual(sent, [10, 30], "then only the latest");
  done.shift()!();
  await new Promise((r) => setTimeout(r, 0));
  seek(40);
  assert.deepEqual(sent, [10, 30, 40], "and straight away when idle");
});
