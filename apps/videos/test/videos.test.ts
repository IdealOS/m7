import assert from "node:assert/strict";
import { test } from "node:test";

import type { Doc } from "moxonkit";
import { readFileSync } from "node:fs";

import { afterDeleting, clipOf, clock, controlsShow, details, doubleClicks, fitted, frameAt, nameOf, newestFirst, PLAYER_ACTIONS, seeker, videoCount } from "../src/videos.ts";

const doc = (id: string, data: Record<string, unknown>) => ({ id, type: "Video", data }) as unknown as Doc;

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

test("deleting videos selects the one after them, or the last one left", () => {
  const clips = ["a", "b", "c", "d"].map((id) => ({ id, title: id.toUpperCase() }));
  assert.equal(afterDeleting(clips, ["b"]), "c");
  assert.equal(afterDeleting(clips, ["a", "b"]), "c");
  assert.equal(afterDeleting(clips, ["a", "c"]), "b");
  assert.equal(afterDeleting(clips, ["d"]), "c");
  assert.equal(afterDeleting(clips, ["a", "b", "c", "d"]), undefined);
});

test("one video is called by its title, more by how many", () => {
  assert.equal(nameOf([{ id: "a", title: "Beach day" }]), "“Beach day”");
  assert.equal(nameOf([{ id: "a", title: "A" }, { id: "b", title: "B" }]), "2 videos");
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

test("the player's keys ask for its own actions", () => {
  const keymap = JSON.parse(readFileSync(new URL("../keymap.json", import.meta.url), "utf8")) as Record<string, string>;
  const does = (chord: string) => PLAYER_ACTIONS.find((a) => a.id === keymap[chord])?.does;
  assert.deepEqual(does("Space"), { kind: "toggle" });
  assert.deepEqual(does("K"), { kind: "toggle" });
  assert.deepEqual(does("J"), { kind: "skip", by: -10 });
  assert.deepEqual(does("L"), { kind: "skip", by: 10 });
  assert.deepEqual(does("0"), { kind: "start" });
  assert.deepEqual(does("Home"), { kind: "start" });
  assert.deepEqual(does("Left"), { kind: "skip", by: -5 });
  assert.deepEqual(does("Right"), { kind: "skip", by: 5 });
  assert.deepEqual(does("F"), { kind: "full" });
  // And one of the library's, in main.ts.
  for (const id of Object.values(keymap)) assert.ok(id === "videos.delete" || PLAYER_ACTIONS.some((a) => a.id === id), `${id} is declared`);
});

test("two quick clicks are a double click, and a third starts over", () => {
  let at = 0;
  let times = 0;
  const click = doubleClicks(() => times++, () => at);
  const clicks = (...when: number[]) => {
    times = 0;
    for (at of when) click();
    return times;
  };
  assert.equal(clicks(1000), 0);
  assert.equal(clicks(2000, 2300), 1);
  assert.equal(clicks(4000, 4500), 0, "too slow");
  assert.equal(clicks(6000, 6200, 6400), 1);
  assert.equal(clicks(8000, 8100, 8200, 8300), 2);
});

test("over a video that fills the screen, the controls come with the pointer", () => {
  const at = { full: true, pointer: false, playing: true };
  assert.equal(controlsShow(at), false);
  assert.equal(controlsShow({ ...at, pointer: true }), true);
  assert.equal(controlsShow({ ...at, playing: false }), true, "paused, or over");
  assert.equal(controlsShow({ ...at, full: false }), true, "in a window");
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
