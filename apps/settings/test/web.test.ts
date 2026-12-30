import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { BLOCK_ADS_KEY, blocksAds } from "../src/web.ts";

test("adverts are blocked unless the setting is false", () => {
  assert.equal(blocksAds(undefined), true);
  assert.equal(blocksAds(true), true);
  assert.equal(blocksAds(null), true);
  assert.equal(blocksAds(false), false);
});

test("the services follow the same setting, and Settings may write it", () => {
  const read = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8");
  assert.ok(read("../../../crates/webfilter/src/lib.rs").includes(`SETTING: &str = "${BLOCK_ADS_KEY}"`));
  assert.ok(read("../package.json").includes(`"${BLOCK_ADS_KEY}"`));
});
