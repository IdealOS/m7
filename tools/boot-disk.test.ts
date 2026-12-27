// The image's boot-disk script (usr/libexec/idealos/boot-disk), which finds /data and
// the boot partition at startup, run against a fake /sys with a stand-in blkid. What
// matters most: a PC started from a USB drive never gets a partition of its own
// internal disk back.
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const SCRIPT = new URL("../image/board/common/rootfs-overlay/usr/libexec/idealos/boot-disk", import.meta.url).pathname;

/** Each disk's partitions by name, with the label blkid finds on each. */
type Disks = Record<string, Record<string, string>>;

/** Run `boot-disk what` on a machine with `disks`, its root file system on `root`. */
function run(disks: Disks, root: string, what: string, mounts?: string) {
  const dir = mkdtempSync(join(tmpdir(), "boot-disk-"));
  try {
    const bin = join(dir, "bin");
    const numbers = join(dir, "sys/dev/block");
    mkdirSync(bin);
    mkdirSync(numbers, { recursive: true });
    const labels: string[] = [];
    let rootNumber = "";
    Object.entries(disks).forEach(([disk, parts], major) => {
      const at = join(dir, "sys/devices", disk);
      mkdirSync(join(at, "queue"), { recursive: true });
      symlinkSync(at, join(numbers, `${major + 1}:0`));
      Object.entries(parts).forEach(([part, label], i) => {
        mkdirSync(join(at, part));
        writeFileSync(join(at, part, "partition"), `${i + 1}\n`);
        symlinkSync(join(at, part), join(numbers, `${major + 1}:${i + 1}`));
        labels.push(`/dev/${part}) echo "${label}" ;;`);
        if (part === root) rootNumber = `${major + 1}:${i + 1}`;
      });
      if (disk === root) rootNumber = `${major + 1}:0`;
    });
    writeFileSync(join(bin, "blkid"), `#!/bin/sh\nfor last; do :; done\ncase "$last" in\n${labels.join("\n")}\nesac\n`);
    chmodSync(join(bin, "blkid"), 0o755);
    const table = join(dir, "mountinfo");
    writeFileSync(
      table,
      mounts ?? `21 1 ${rootNumber} / / ro - ext4 /dev/root ro\n22 21 0:5 / /dev rw - devtmpfs devtmpfs rw\n`,
    );
    const r = spawnSync("/bin/sh", [SCRIPT, what], {
      encoding: "utf8",
      env: { PATH: `${bin}:/usr/bin:/bin`, BOOT_SYS: join(dir, "sys"), BOOT_MOUNTS: table },
    });
    return { out: r.stdout.trim(), err: r.stderr, status: r.status };
  } finally {
    rmSync(dir, { recursive: true });
  }
}

const card = { mmcblk0p1: "", mmcblk0p2: "root-a", mmcblk0p3: "root-a", mmcblk0p4: "data" };
const usb = { sda1: "IDEALOS", sda2: "root-a", sda3: "root-a", sda4: "data" };

test("on the Pi: the card's first and data partitions, from either slot", () => {
  for (const root of ["mmcblk0p2", "mmcblk0p3"]) {
    assert.equal(run({ mmcblk0: card }, root, "boot").out, "/dev/mmcblk0p1");
    assert.equal(run({ mmcblk0: card }, root, "data").out, "/dev/mmcblk0p4");
  }
});

test("a PC started from USB leaves its internal disk alone", () => {
  // Windows' EFI partition first, and one labelled data, on the disk listed first.
  const internal = { mmcblk0p1: "SYSTEM", mmcblk0p2: "", mmcblk0p3: "data" };
  const disks = { mmcblk0: internal, sda: usb };
  assert.equal(run(disks, "sda2", "boot").out, "/dev/sda1");
  assert.equal(run(disks, "sda2", "data").out, "/dev/sda4");
});

test("no data partition of ours: another disk's isn't used instead", () => {
  const r = run({ mmcblk0: { mmcblk0p1: "data" }, sda: { sda1: "", sda2: "root-a" } }, "sda2", "data");
  assert.equal(r.status, 1);
  assert.equal(r.out, "");
  assert.match(r.err, /no partition labelled data on sda/);
});

test("a root that isn't on a partition finds nothing", () => {
  assert.equal(run({ mmcblk0: card, vda: {} }, "vda", "data").status, 1);
  const none = run({ mmcblk0: card }, "", "boot", "22 21 0:5 / /dev rw - devtmpfs devtmpfs rw\n");
  assert.equal(none.status, 1);
  assert.equal(none.out, "");
});
