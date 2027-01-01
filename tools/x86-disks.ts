// Disks for the PC image's tests in QEMU, made with macOS's own tools, and a free port.
import { spawnSync } from "node:child_process";
import { closeSync, copyFileSync, mkdirSync, openSync, readFileSync, truncateSync, writeFileSync, writeSync } from "node:fs";
import { createServer } from "node:net";
import { join } from "node:path";

export const MB = 1024 * 1024;
const SECTOR = 512;

function must(cmd: string, argv: string[]): string {
  const r = spawnSync(cmd, argv, { encoding: "utf8" });
  if (r.status !== 0) throw new Error(`${cmd} failed: ${r.stderr}`);
  return r.stdout;
}

/** A 64 MB FAT filesystem called `label`, with what `fill` puts in it. */
export function fatImage(work: string, label: string, fill: (dir: string) => void): Buffer {
  const fat = join(work, `${label}.fat`);
  must("mkfile", ["-n", "64m", fat]);
  const raw = ["-imagekey", "diskimage-class=CRawDiskImage"];
  let dev = must("hdiutil", ["attach", "-nomount", ...raw, fat]).trim().split(/\s+/)[0];
  must("newfs_msdos", ["-F", "32", "-v", label, dev]);
  must("hdiutil", ["detach", dev]);
  const at = join(work, label);
  mkdirSync(at);
  dev = must("hdiutil", ["attach", ...raw, "-nobrowse", "-mountpoint", at, fat]).trim().split(/\s+/)[0];
  fill(at);
  must("hdiutil", ["detach", dev]);
  return readFileSync(fat);
}

/** A disk of `size` bytes: an MBR, and partitions of these types one after another. */
export function disk(path: string, size: number, contents: { type: number; bytes: Buffer }[]): void {
  const mbr = Buffer.alloc(SECTOR);
  const fd = openSync(path, "w");
  let start = MB;
  contents.forEach((p, i) => {
    const e = 446 + i * 16;
    mbr[e + 4] = p.type;
    mbr.writeUInt32LE(start / SECTOR, e + 8);
    mbr.writeUInt32LE(p.bytes.length / SECTOR, e + 12);
    writeSync(fd, p.bytes, 0, p.bytes.length, start);
    start += p.bytes.length;
  });
  mbr.writeUInt16LE(0xaa55, 510);
  writeSync(fd, mbr, 0, SECTOR, 0);
  closeSync(fd);
  truncateSync(path, size);
}

/** What the other system says on the console once it's started. */
export const OTHER = "THE OTHER SYSTEM";
/** A disk with another system on it: a GRUB that says so and does no more. `grub` is
 * the image's own bootx64.efi. */
export function otherSystem(work: string, path: string, grub: string): void {
  const fat = fatImage(work, "OTHER", (dir) => {
    mkdirSync(join(dir, "EFI/BOOT"), { recursive: true });
    copyFileSync(grub, join(dir, "EFI/BOOT/bootx64.efi"));
    writeFileSync(join(dir, "EFI/BOOT/grub.cfg"), `echo "${OTHER}"\n`);
  });
  disk(path, 128 * MB, [{ type: 0xef, bytes: fat }]);
}

export async function freePort(): Promise<number> {
  const srv = createServer();
  await new Promise<void>((done) => srv.listen(0, "127.0.0.1", done));
  const addr = srv.address();
  await new Promise((done) => srv.close(done));
  if (addr === null || typeof addr === "string") throw new Error("no port");
  return addr.port;
}
