import { test } from "node:test";
import assert from "node:assert/strict";
import { countLines, countTests, language, makeRecord, parsePairs, sourceMetrics } from "./metrics.ts";

test("language: by extension, shebang for extensionless scripts, and nothing excluded", () => {
  assert.equal(language("crates/db/src/lib.rs", ""), "rust");
  assert.equal(language("apps/music/src/main.ts", ""), "typescript");
  assert.equal(language("crates/compositor/src/x.wgsl", ""), "wgsl");
  assert.equal(language("tools/pi-who", "#!/bin/sh\nset -eu"), "shell");
  assert.equal(language("tools/README", "Some words"), undefined);
  assert.equal(language("third_party/x/lib.rs", ""), undefined);
  assert.equal(language("apps/music/dist/app.js", ""), undefined);
  assert.equal(language("docs/index.md", ""), "docs");
  assert.equal(language("Cargo.lock", ""), undefined);
});

test("countLines skips blank lines", () => {
  assert.equal(countLines("a\n\n  \nb\n"), 2);
  assert.equal(countLines(""), 0);
});

test("countTests: Rust attributes and TS test() calls in test files only", () => {
  assert.equal(countTests("a.rs", "#[test]\nfn a() {}\n    #[tokio::test]\nfn b() {}\n// #[test]\n"), 2);
  assert.equal(countTests("a.test.ts", 'test("a", () => {});\n  it("b", () => {});\nnotatest("c");\n'), 2);
  assert.equal(countTests("a.ts", 'test("a", () => {});\n'), 0);
});

test("parsePairs takes numbers and refuses anything else", () => {
  assert.deepEqual(parsePairs(["frame.p99_ms=12.5", "rss.compositor_kib=81234", "x=-1e3"]), {
    "frame.p99_ms": 12.5,
    "rss.compositor_kib": 81234,
    x: -1000,
  });
  assert.throws(() => parsePairs(["a=b"]));
  assert.throws(() => parsePairs(["a b=1"]));
});

test("a record of this checkout has the commit and plausible numbers", () => {
  const rec = makeRecord("HEAD", "test", sourceMetrics("HEAD"), new Date(0));
  assert.match(rec.sha, /^[0-9a-f]{40}$/);
  assert.ok(!Number.isNaN(Date.parse(rec.date)));
  assert.equal(rec.recorded, "1970-01-01T00:00:00.000Z");
  const m = rec.metrics;
  assert.ok(m["loc.rust"] > 1000, `loc.rust ${m["loc.rust"]}`);
  assert.ok(m["loc.total"] >= m["loc.rust"] + m["loc.typescript"]);
  assert.ok(m["crates"] > 5 && m["apps"] > 5);
  assert.ok(m["tests.total"] > 0);
  assert.ok(m["deps.cargo"] > 10);
  for (const v of Object.values(m)) assert.ok(Number.isFinite(v));
});
