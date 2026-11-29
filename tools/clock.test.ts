// The image's clock script (usr/libexec/idealos/clock), run with a stand-in
// `date` so nothing touches this computer's clock.
import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const SCRIPT = new URL("../image/board/common/rootfs-overlay/usr/libexec/idealos/clock", import.meta.url).pathname;

// `date -u +%s` prints $NOW; `date -u -s @N` records N in $SET; anything else
// prints a readable time.
const FAKE_DATE = `#!/bin/sh
case "$*" in
"-u +%s") echo "$NOW" ;;
"-u -s @"*) echo "\${3#@}" >"$SET" ;;
*) echo "a readable time" ;;
esac
`;

interface Run {
  now: number;
  saved?: string;
  built?: string;
  args: string[];
}

function run({ now, saved, built, args }: Run): { set?: number; saved?: string; out: string } {
  const dir = mkdtempSync(join(tmpdir(), "clock-test-"));
  try {
    writeFileSync(join(dir, "date"), FAKE_DATE);
    chmodSync(join(dir, "date"), 0o755);
    const files = { saved: join(dir, "clock"), built: join(dir, "built"), set: join(dir, "set") };
    if (saved !== undefined) writeFileSync(files.saved, saved);
    if (built !== undefined) writeFileSync(files.built, built);
    const out = execFileSync("/bin/sh", [SCRIPT, ...args], {
      encoding: "utf8",
      env: {
        PATH: `${dir}:/usr/bin:/bin`,
        NOW: String(now),
        SET: files.set,
        CLOCK_SAVED: files.saved,
        CLOCK_BUILT: files.built,
      },
    });
    return {
      out,
      set: existsSync(files.set) ? Number(readFileSync(files.set, "utf8")) : undefined,
      saved: existsSync(files.saved) ? readFileSync(files.saved, "utf8") : undefined,
    };
  } finally {
    rmSync(dir, { recursive: true });
  }
}

test("restore moves a 1970 clock to the last time saved", () => {
  const r = run({ now: 120, saved: "1795900000\n", built: "1795000000\n", args: ["restore"] });
  assert.equal(r.set, 1795900000);
  assert.match(r.out, /^clock: set to/);
});

test("restore falls back to when the image was built", () => {
  assert.equal(run({ now: 120, built: "1795000000\n", args: ["restore"] }).set, 1795000000);
  assert.equal(run({ now: 120, saved: "1700000000\n", built: "1795000000\n", args: ["restore"] }).set, 1795000000);
});

test("restore never moves the clock back", () => {
  const r = run({ now: 1796000000, saved: "1795900000\n", built: "1795000000\n", args: ["restore"] });
  assert.equal(r.set, undefined);
  assert.equal(r.out, "");
});

test("restore ignores a damaged or missing file", () => {
  assert.equal(run({ now: 120, saved: "garbage\n", args: ["restore"] }).set, undefined);
  assert.equal(run({ now: 120, args: ["restore"] }).set, undefined);
});

test("save and ntpd's hooks keep the latest time", () => {
  for (const hook of ["save", "step", "periodic", "stratum"]) {
    assert.equal(run({ now: 1796000000, saved: "1795900000\n", args: [hook] }).saved, "1796000000\n", hook);
  }
  assert.equal(run({ now: 1796000000, args: [] }).saved, "1796000000\n");
});

test("save never writes an earlier time, and unsync saves nothing", () => {
  assert.equal(run({ now: 120, saved: "1795900000\n", args: ["save"] }).saved, "1795900000\n");
  assert.equal(run({ now: 1796000000, args: ["unsync"] }).saved, undefined);
});
