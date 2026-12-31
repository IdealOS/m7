// tools/_vm.sh copies a checkout to the build VM, and nothing else. Run with stand-ins
// for rsync and limactl, which only write down what they were asked for.

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, test } from "node:test";

let dir: string;
let repo: string;

beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), "vm-sync-"));
  // A checkout, in a folder of other things.
  repo = join(dir, "projects/checkout");
  for (const d of ["tools", "image", ".git"]) mkdirSync(join(repo, d), { recursive: true });
  cpSync(join(import.meta.dirname, "_vm.sh"), join(repo, "tools/_vm.sh"));
  writeFileSync(join(repo, "image/external.desc"), "name: TEST\n");
  for (const sync of ["vm_sync", "vm_sync_src"]) {
    writeFileSync(join(repo, "tools", sync), `. "$(dirname "$0")/_vm.sh"\n${sync}\n`);
  }
  mkdirSync(join(dir, "bin"));
  for (const program of ["rsync", "limactl"]) {
    const path = join(dir, "bin", program);
    writeFileSync(path, `#!/bin/sh\necho "${program} $*" >>"${dir}/asked"\n`);
    chmodSync(path, 0o755);
  }
});

afterEach(() => rmSync(dir, { recursive: true, force: true }));

function sh(...args: string[]) {
  const env = { ...process.env, PATH: `${dir}/bin:${process.env.PATH}`, HOME: dir, IDEALOS_BUILD_HOME: dir };
  const { status, stderr } = spawnSync("sh", args, { cwd: repo, env, encoding: "utf8" });
  const asked = join(dir, "asked");
  const log = existsSync(asked) ? readFileSync(asked, "utf8") : "";
  return { status, stderr, copies: log.split("\n").filter((l) => l.startsWith("rsync")) };
}

test("a script in tools/ copies its checkout", () => {
  for (const [i, sync] of ["vm_sync", "vm_sync_src"].entries()) {
    const { status, stderr, copies } = sh(join(repo, "tools", sync));
    assert.equal(status, 0, stderr);
    assert.equal(copies.length, i + 1);
    assert.ok(copies[i].includes(`${repo}/ `), copies[i]);
  }
});

test("sourced by hand it copies nothing, and says why", () => {
  for (const sync of ["vm_sync", "vm_sync_src"]) {
    const { status, stderr, copies } = sh("-c", `. tools/_vm.sh; ${sync}; echo went on`);
    assert.equal(status, 1);
    assert.match(stderr, /isn't a checkout of this repo/);
    assert.deepEqual(copies, []);
  }
  assert.ok(!existsSync(join(dir, "projects/build-stamp.env")), "and it leaves no file there");
});

test("a folder that isn't a checkout, or isn't this repo's, isn't copied", () => {
  for (const missing of [".git", "image/external.desc"]) {
    rmSync(join(repo, missing), { recursive: true });
    assert.equal(sh(join(repo, "tools/vm_sync")).status, 1, `without ${missing}`);
    mkdirSync(join(repo, ".git"), { recursive: true });
  }
  assert.deepEqual(sh("-c", "true").copies, []);
});
