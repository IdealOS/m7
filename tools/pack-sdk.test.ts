import assert from "node:assert/strict";
import { test } from "node:test";

import { execFileSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

import { names, parseArgs, pathFrom, sshArgs, testTsconfig, tsconfig } from "../sdk/bin/idealos.ts";
import { EXAMPLES, layout, readmeFrom } from "./pack-sdk.ts";

test("an app's names come from its folder unless given", () => {
  assert.deepEqual(names("/x/reading-list"), { id: "org.example.reading-list", name: "Reading List", pkg: "reading-list", type: "ReadingListItem" });
  assert.deepEqual(names("/x/myApp", "com.me.app", "My App"), { id: "com.me.app", name: "My App", pkg: "my-app", type: "MyAppItem" });
  assert.throws(() => names("/x/---"), /--name/);
});

test("flags take values, booleans don't", () => {
  assert.deepEqual(parseArgs(["a", "--watch", "--socket", "s"], ["watch"]), { rest: ["a"], flags: { watch: "yes", socket: "s" } });
  assert.throws(() => parseArgs(["--socket"]), /needs a value/);
});

test("tsconfig paths are relative within a top folder, absolute across", () => {
  assert.equal(pathFrom("/home/a/app", "/home/sdk/x.ts"), "../../sdk/x.ts");
  assert.equal(pathFrom("/tmp/app", "/home/sdk/x.ts"), "/home/sdk/x.ts");
  const t = JSON.parse(tsconfig("/home/a/app", "/home/sdk"));
  assert.equal(t.extends, "../../sdk/tsconfig.json");
  assert.deepEqual(t.compilerOptions.paths["@idealos/sdk"], ["../../sdk/src/index.ts"]);
  assert.deepEqual(JSON.parse(testTsconfig("/home/a/app/test", "/home/sdk")).include, [".", "../../../sdk/app-env.d.ts"]);
});

test("ssh goes as root unless told", () => {
  assert.deepEqual(sshArgs({ device: "pi" }), ["-o", "BatchMode=yes", "root@pi"]);
  assert.deepEqual(sshArgs({ device: "pi", port: "2222", user: "me", key: "k" }), ["-o", "BatchMode=yes", "-p", "2222", "-i", "k", "me@pi"]);
  assert.deepEqual(sshArgs({ device: "pi", "known-hosts": "kh" }), ["-o", "BatchMode=yes", "-o", "UserKnownHostsFile=kh", "root@pi"]);
});

test("the README's links go into docs/", () => {
  assert.equal(readmeFrom("[a](tutorial.md) [b](ui.md#x) [c](../api.md) [d](https://x/y.md)"), "[a](docs/tutorial.md) [b](docs/ui.md#x) [c](docs/api.md) [d](https://x/y.md)");
});

test("the layout has the CLI, the SDK, the docs and the examples", () => {
  const dir = join(mkdtempSync(join(tmpdir(), "pack-sdk-")), "idealos-sdk");
  try {
    layout(dir);
    for (const p of ["idealos", "README.md", "docs/getting-started.md", "docs/widgets.md", "docs/widgets/button.png", "sdk/widget-examples/button.ts", "docs/api.md", "sdk/src/index.ts", "sdk/bin/idealos.ts", "sdk/templates/list/package.json", "sdk/app-env.d.ts", "tools/build-app.ts"]) {
      assert.ok(existsSync(join(dir, p)), p);
    }
    for (const name of Object.keys(EXAMPLES)) {
      const ex = join(dir, "examples", name);
      assert.ok(!existsSync(join(ex, "dist")) && !existsSync(join(ex, "check")), name);
      assert.equal(JSON.parse(readFileSync(join(ex, "tsconfig.json"), "utf8")).extends, "../../sdk/tsconfig.json");
      assert.equal(JSON.parse(readFileSync(join(ex, "package.json"), "utf8")).scripts, undefined);
    }
    assert.match(readFileSync(join(dir, "docs", "tutorial.md"), "utf8"), /\]\(api\.md|data\.md/);
    assert.doesNotMatch(readFileSync(join(dir, "docs", "ui.md"), "utf8"), /\]\(\.\.\/api\.md/);
    // The CLI runs from the layout.
    assert.match(execFileSync(join(dir, "idealos"), ["help"], { encoding: "utf8" }), /usage: idealos/);
  } finally {
    rmSync(dirname(dir), { recursive: true, force: true });
  }
});
