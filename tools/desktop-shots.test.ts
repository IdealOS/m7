import assert from "node:assert/strict";
import { test } from "node:test";

import { appsIn, chosen, ffmpegArgs, parse, videoOf } from "./desktop-shots.ts";

test("every scene, unless some are named", () => {
  const all = ["shader-lab-wave", "candy-cane-snow"];
  assert.deepEqual(chosen(all, []), ["candy-cane-snow", "shader-lab-wave"]);
  assert.deepEqual(chosen(all, ["shader-lab-wave"]), ["shader-lab-wave"]);
  assert.throws(() => chosen(all, ["beach"]), /no scene named beach/);
});

test("options, with 2x pictures in target/desktop-shots by default", () => {
  assert.deepEqual(parse([]), { out: "target/desktop-shots", videos: null, scale: "2", scenes: [] });
  assert.deepEqual(parse(["--scale", "1", "--out", "x", "--videos", "none", "a"]), { out: "x", videos: "none", scale: "1", scenes: ["a"] });
  assert.throws(() => parse(["--scale"]), /needs a value/);
  assert.throws(() => parse(["--fast"]), /unknown option/);
});

test("the apps a scene shows, each once", () => {
  assert.deepEqual(appsIn({ windows: [{ app: "music" }, { app: "notes" }, { app: "music" }] }), ["music", "notes"]);
  assert.deepEqual(appsIn({}), []);
});

test("a scene's video, with its defaults", () => {
  assert.equal(videoOf({}), null);
  assert.equal(videoOf({ video: false }), null);
  assert.deepEqual(videoOf({ video: {} }), { seconds: 6, fps: 30, scale: null });
  assert.deepEqual(videoOf({ video: { seconds: 8, fps: 24, scale: 1.2 } }), { seconds: 8, fps: 24, scale: "1.2" });
  assert.throws(() => videoOf({ video: true }), /"video" is/);
  assert.throws(() => videoOf({ video: { fps: 0 } }), /fps is a number above 0/);
});

test("ffmpeg makes H.264 from the numbered frames", () => {
  const args = ffmpegArgs("/tmp/f", 30, "out.mp4");
  assert.deepEqual(args.slice(args.indexOf("-framerate"), args.indexOf("-framerate") + 4), ["-framerate", "30", "-i", "/tmp/f/frame-%04d.png"]);
  assert.ok(args.includes("libx264") && args.includes("yuv420p"));
  assert.equal(args.at(-1), "out.mp4");
});
