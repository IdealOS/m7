import assert from "node:assert/strict";
import { test } from "node:test";

import { behindOf, chosen, parse, shotsOf } from "./app-shots.ts";

test("every app but the web browser, unless named", () => {
  const all = ["web", "music", "videos", "gallery", "editor"];
  assert.deepEqual(chosen(all, []), ["editor", "gallery", "music", "videos"]);
  assert.deepEqual(chosen(all, ["web"]), ["web"], "named, it's captured");
  assert.throws(() => chosen(all, ["mail"]), /no app named mail/);
});

test("options, with 2x light pictures in target/app-shots by default", () => {
  assert.deepEqual(parse([]), { out: "target/app-shots", scale: "2", theme: "light", apps: [] });
  assert.deepEqual(parse(["--theme", "dark", "--scale", "1", "--out", "x", "music"]), { out: "x", scale: "1", theme: "dark", apps: ["music"] });
  assert.throws(() => parse(["--theme", "blue"]), /light or dark/);
  assert.throws(() => parse(["--scale"]), /needs a value/);
  assert.throws(() => parse(["--fast"]), /unknown option/);
});

test("an app's pictures: APP.png, and APP-NAME.png for each screenshot-NAME.json", () => {
  assert.deepEqual(shotsOf("counter", ["package.json", "src"]), [{ name: "counter" }]);
  assert.deepEqual(shotsOf("reader", ["screenshot-open.json", "screenshot.json", "screenshot", "screenshot-.json"]), [
    { name: "reader", setup: "screenshot.json" },
    { name: "reader-open", setup: "screenshot-open.json" },
  ]);
});

test("the app a setup opens behind the captured one, which is built first", () => {
  assert.equal(behindOf('{"behind": {"app": "clock", "x": 0, "y": 0, "w": 300, "h": 200}}'), "clock");
  assert.equal(behindOf('{"docs": []}'), undefined);
});
