// tools/build-device-bins mirrors a checkout's source into the one Buildroot build
// directory every checkout shares. Cargo rebuilds a crate only when a source is
// newer than its last build, so the mirror has to date what it changes now: with
// rsync -a an older checkout's file kept its old date, and the last checkout's
// code stayed in the programs.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

/** The mirror's rsync options, as the tool has them. */
function mirrorFlags(): string[] {
  const text = readFileSync(new URL("./build-device-bins", import.meta.url), "utf8");
  const line = /^\s*rsync (.*) --exclude \.git/m.exec(text);
  assert.ok(line, "the mirror's rsync line");
  return line[1].split(/\s+/);
}

test("a file that differs is dated now, whatever its date in the checkout", () => {
  const dir = mkdtempSync(join(tmpdir(), "device-bins-"));
  try {
    const [a, b, build] = ["a", "b", "build"].map((d) => join(dir, d));
    for (const d of [a, b]) mkdirSync(join(d, "src"), { recursive: true });
    const day = 86_400;
    const now = Math.floor(Date.now() / 1000);
    // Checkout A: edited an hour ago. Checkout B: other code, last edited a week ago.
    writeFileSync(join(a, "src/lib.rs"), "fn a() {}\n");
    writeFileSync(join(a, "src/same.rs"), "fn same() {}\n");
    utimesSync(join(a, "src/lib.rs"), now - 3600, now - 3600);
    utimesSync(join(a, "src/same.rs"), now - 3600, now - 3600);
    writeFileSync(join(b, "src/lib.rs"), "fn b() {}\n");
    writeFileSync(join(b, "src/same.rs"), "fn same() {}\n");
    utimesSync(join(b, "src/lib.rs"), now - 7 * day, now - 7 * day);
    utimesSync(join(b, "src/same.rs"), now - 7 * day, now - 7 * day);
    const mirror = (from: string) => execFileSync("rsync", [...mirrorFlags(), "--exclude", ".git", `${from}/`, build]);

    mirror(a);
    // A's build happened half an hour ago: what cargo compares sources with.
    const built = now - 1800;
    utimesSync(join(build, "src/lib.rs"), built - 60, built - 60);
    utimesSync(join(build, "src/same.rs"), built - 60, built - 60);

    mirror(b);
    assert.equal(readFileSync(join(build, "src/lib.rs"), "utf8"), "fn b() {}\n");
    assert.ok(statSync(join(build, "src/lib.rs")).mtimeMs / 1000 > built, "the changed file is newer than the last build");
    assert.ok(statSync(join(build, "src/same.rs")).mtimeMs / 1000 < built, "an unchanged file keeps its date: no needless rebuild");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
