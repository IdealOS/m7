// The image's grow-data script (usr/libexec/idealos/grow-data), run against a fake
// /sys/class/block with stand-in blkid, sfdisk, partx and resize2fs, so nothing
// touches a real disk.
import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const SCRIPT = new URL("../image/board/common/rootfs-overlay/usr/libexec/idealos/grow-data", import.meta.url).pathname;

interface Part {
  name: string;
  start: number;
  size: number;
}

interface Disk {
  name: string;
  /** Sectors. */
  size: number;
  table: "gpt" | "dos";
  parts: Part[];
}

// Each stand-in logs its arguments (and sfdisk its input) to $LOG. partx -u stands
// in for the kernel reading the new table: it sets the partition's size to $GROWN.
const STUBS: Record<string, string> = {
  blkid: `#!/bin/sh\necho "$TABLE"\n`,
  sfdisk: `#!/bin/sh\nin=""; case "$*" in *-N*) in=" <$(cat)>" ;; esac\necho "sfdisk $*$in" >>"$LOG"\n`,
  partx: `#!/bin/sh\necho "partx $*" >>"$LOG"\necho "$GROWN" >"$PART_SIZE"\n`,
  resize2fs: `#!/bin/sh\necho "resize2fs $*" >>"$LOG"\n[ -z "$RESIZE_FAILS" ]\n`,
};

function run(disk: Disk, args: string[], opts: { note?: string; resizeFails?: boolean } = {}) {
  const dir = mkdtempSync(join(tmpdir(), "grow-test-"));
  try {
    const bin = join(dir, "bin");
    mkdirSync(bin);
    for (const [name, body] of Object.entries(STUBS)) {
      writeFileSync(join(bin, name), body);
      chmodSync(join(bin, name), 0o755);
    }
    // /sys/class/block/X links to the device's directory; partitions sit inside
    // their disk's directory.
    const devices = join(dir, "devices", disk.name);
    const cls = join(dir, "class");
    mkdirSync(devices, { recursive: true });
    mkdirSync(cls);
    writeFileSync(join(devices, "size"), `${disk.size}\n`);
    symlinkSync(devices, join(cls, disk.name));
    disk.parts.forEach((p, i) => {
      const d = join(devices, p.name);
      mkdirSync(d);
      writeFileSync(join(d, "partition"), `${i + 1}\n`);
      writeFileSync(join(d, "start"), `${p.start}\n`);
      writeFileSync(join(d, "size"), `${p.size}\n`);
      symlinkSync(d, join(cls, p.name));
    });
    const data = disk.parts[disk.parts.length - 1];
    const note = join(dir, "grown");
    if (opts.note !== undefined) writeFileSync(note, opts.note);
    const log = join(dir, "log");
    const out = execFileSync("/bin/sh", [SCRIPT, ...args], {
      encoding: "utf8",
      env: {
        PATH: `${bin}:/usr/bin:/bin`,
        GROW_SYS: cls,
        GROW_NOTE: note,
        LOG: log,
        TABLE: disk.table,
        GROWN: String(disk.size - data.start - 34),
        PART_SIZE: join(devices, data.name, "size"),
        RESIZE_FAILS: opts.resizeFails ? "1" : "",
      },
    });
    return {
      out,
      log: existsSync(log) ? readFileSync(log, "utf8").trim().split("\n") : [],
      note: existsSync(note) ? readFileSync(note, "utf8") : undefined,
    };
  } finally {
    rmSync(dir, { recursive: true });
  }
}

const GB = 2 * 1024 * 1024; // sectors
const pi = (cardGb: number): Disk => ({
  name: "mmcblk0",
  size: cardGb * GB,
  table: "dos",
  parts: [
    { name: "mmcblk0p1", start: 8192, size: 131072 },
    { name: "mmcblk0p2", start: 139264, size: 2 * GB },
    { name: "mmcblk0p3", start: 139264 + 2 * GB, size: 2 * GB },
    { name: "mmcblk0p4", start: 139264 + 4 * GB, size: 2 * GB },
  ],
});

test("the Pi's data partition grows to fill a bigger card", () => {
  const r = run(pi(32), ["partition", "/dev/mmcblk0p4"]);
  assert.deepEqual(r.log, [
    "sfdisk --no-reread --no-tell-kernel -N 4 /dev/mmcblk0 <, +>",
    "partx -u --nr 4 /dev/mmcblk0",
  ]);
  assert.match(r.out, /growing mmcblk0p4 from 2048 MB to fill mmcblk0 \(32768 MB\)/);
});

test("on a GPT disk the backup table moves to the new end first", () => {
  const qemu: Disk = {
    name: "vda",
    size: 8 * GB,
    table: "gpt",
    parts: [
      { name: "vda1", start: 2048, size: GB },
      { name: "vda2", start: 2048 + GB, size: GB },
      { name: "vda3", start: 2048 + 2 * GB, size: GB },
    ],
  };
  const r = run(qemu, ["partition", "/dev/vda3"]);
  assert.deepEqual(r.log, [
    "sfdisk --no-reread --no-tell-kernel --relocate gpt-bak-std /dev/vda",
    "sfdisk --no-reread --no-tell-kernel -N 3 /dev/vda <, +>",
    "partx -u --nr 3 /dev/vda",
  ]);
});

test("a card the image already fills is left alone", () => {
  const exact = pi(6);
  exact.size = exact.parts[3].start + exact.parts[3].size + 1000;
  assert.deepEqual(run(exact, ["partition", "/dev/mmcblk0p4"]).log, []);
});

test("only the last partition grows", () => {
  const r = run(pi(32), ["partition", "/dev/mmcblk0p3"]);
  assert.deepEqual(r.log, []);
  assert.match(r.out, /isn't the last partition/);
});

test("the file system grows once for each partition size", () => {
  const size = String(2 * GB);
  const first = run(pi(32), ["filesystem", "/dev/mmcblk0p4"]);
  assert.deepEqual(first.log, ["resize2fs /dev/mmcblk0p4"]);
  assert.equal(first.note, `${size}\n`);
  assert.deepEqual(run(pi(32), ["filesystem", "/dev/mmcblk0p4"], { note: `${size}\n` }).log, []);
  // A failed resize isn't noted, so the next boot tries again.
  const failed = run(pi(32), ["filesystem", "/dev/mmcblk0p4"], { resizeFails: true });
  assert.equal(failed.note, undefined);
  assert.match(failed.out, /couldn't grow/);
});
