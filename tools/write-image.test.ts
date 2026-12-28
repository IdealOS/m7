// tools/_write-image.sh: the progress line of flash-sd and flash-usb, and that a failed
// write fails them. No disk is written to: only files in a temporary folder.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

const helper = join(import.meta.dirname, "_write-image.sh");

const progress = (total: number, dd: string) =>
  spawnSync("sh", ["-c", `. "$0"; show_progress ${total}`, helper], { input: dd, encoding: "utf8" }).stdout;

test("a progress line has the percentage, amount, speed and time left", () => {
  const out = progress(4e9, "  1000000000 bytes (1000 MB, 954 MiB) transferred 20.000s, 50 MB/s\r");
  assert.equal(out, "\r 25%  1.00 of 4.00 GB  50.0 MB/s  1:00 left\x1b[K");
});

test("it reaches 100% only when everything is written", () => {
  const line = (n: number) => `  ${n} bytes (4 GB, 4 GiB) transferred 80.000s, 50 MB/s\r`;
  assert.match(progress(4e9, line(3_999_999_999)), /^\r 99% /);
  assert.match(progress(4e9, line(4e9)), /^\r100% .* 0:00 left/);
});

test("dd's end replaces the line, and its errors are kept", () => {
  const dd =
    "  1000 bytes (1000 B) transferred 1.000s, 1 kB/s\r" +
    "\ndd: /dev/rdisk9: Input/output error\n1+0 records in\n0+0 records out\n" +
    "2000 bytes transferred in 2.0 secs (1000 bytes/sec)\n";
  const out = progress(4000, dd);
  assert.match(out, /dd: \/dev\/rdisk9: Input\/output error/);
  assert.match(out, / 50% {2}0\.00 of 0\.00 GB written/);
  assert.doesNotMatch(out, /records/);
});

// The rest runs the Mac's own dd, inside a terminal (script) and outside one.
const mac = { skip: process.platform === "darwin" ? false : "flashing is for macOS" };

function write(to: (dir: string) => string, terminal: boolean) {
  const dir = mkdtempSync(join(tmpdir(), "write-image-"));
  try {
    const image = join(dir, "image");
    writeFileSync(image, Buffer.alloc(9_000_000, "idealos"));
    const sh = ["sh", "-euc", `. "$0"; write_image "$1" "$2"; echo written`, helper, image, to(dir)];
    const [cmd, args] = terminal ? ["script", ["-q", "/dev/null", ...sh]] : ["sh", sh.slice(1)];
    const run = spawnSync(cmd, args, {
      env: { ...process.env, SUDO: "" },
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    });
    const same = run.status === 0 && readFileSync(to(dir)).equals(readFileSync(image));
    return { status: run.status, out: run.stdout + run.stderr, same };
  } finally {
    rmSync(dir, { recursive: true });
  }
}

test("in a terminal: writes the image and ends at 100%", mac, () => {
  const run = write((dir) => join(dir, "disk"), true);
  assert.equal(run.status, 0, run.out);
  assert.ok(run.same);
  assert.match(run.out, /100% {2}0\.01 of 0\.01 GB written/);
});

test("not in a terminal: plain output", mac, () => {
  const run = write((dir) => join(dir, "disk"), false);
  assert.equal(run.status, 0, run.out);
  assert.ok(run.same);
  assert.doesNotMatch(run.out, /%|\x1b/);
});

for (const terminal of [true, false]) {
  test(`a failed write stops the script (${terminal ? "" : "not "}in a terminal)`, mac, () => {
    const run = write((dir) => join(dir, "missing", "disk"), terminal);
    assert.notEqual(run.status, 0);
    assert.doesNotMatch(run.out, /written\r?\n$/);
    assert.match(run.out, /No such file or directory/);
  });
}
