// Boot the PC image (tools/build-image x86_64) in QEMU the way a laptop would, and
// check it: UEFI firmware, GRUB, the image on a USB drive, a CPU without AVX (a
// Denverton, the server chip with the IdeaPad 130S's kind of core), and an eMMC inside
// laid out to catch the image out: a FAT first partition holding a wifi.txt, and a
// partition labelled "data". That disk has to come through byte for byte the same.
//
//   node tools/x86-smoke.ts [--screenshot out.png] [--entry N] [--keep]
//
// --entry N picks the Nth line of GRUB's menu (1 is "safe graphics"). --keep leaves
// QEMU running afterwards and says how to reach it. Everything runs on scratch copies.
// On an Apple Silicon Mac the PC is emulated, so this takes several minutes. It can't
// say anything about the laptop's own hardware: GPU, Wi-Fi, touchpad, sound or panel.
import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  closeSync,
  constants,
  copyFileSync,
  createReadStream,
  existsSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  readFileSync,
  rmSync,
  statSync,
  truncateSync,
  writeFileSync,
  writeSync,
} from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { qmp, screendump } from "./qmp.ts";
import { runAsync } from "./run-async.ts";
import { type Check, FIRST_FRAME, openedWindows, screenSize } from "./smoke-checks.ts";

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const OUT = join(REPO, "image/output/x86_64");
const IMAGE = join(OUT, "idealos-x86_64.img");
const BOOT_MS = 10 * 60_000;
/** Apps opened to see that they run: plain ones, a WebAssembly one, and the browser. */
const APPS = ["org.idealos.settings", "org.idealos.files", "org.idealos.notes", "org.idealos.web"];
const MB = 1024 * 1024;
const SECTOR = 512;

const args = process.argv.slice(2);
const value = (name: string) => (args.includes(name) ? args[args.indexOf(name) + 1] : undefined);
const screenshot = value("--screenshot");
const entry = Number(value("--entry") ?? 0);
const keep = args.includes("--keep");

if (!existsSync(IMAGE)) {
  console.error("No PC image. Run: tools/build-image x86_64");
  process.exit(2);
}
const qemuShare = ["/opt/homebrew/share/qemu", "/usr/local/share/qemu", "/usr/share/qemu"].find((d) =>
  existsSync(join(d, "edk2-x86_64-code.fd")),
);
if (!qemuShare) {
  console.error("No UEFI firmware (edk2-x86_64-code.fd). Install QEMU: brew install qemu");
  process.exit(2);
}

const sleep = (ms: number) => new Promise((done) => setTimeout(done, ms));
const work = mkdtempSync(join(tmpdir(), "ix-"));

function must(cmd: string, argv: string[]): string {
  const r = spawnSync(cmd, argv, { encoding: "utf8" });
  if (r.status !== 0) throw new Error(`${cmd} failed: ${r.stderr}`);
  return r.stdout;
}

/** The disk inside the PC: an MBR, 64 MB of FAT with a wifi.txt, then the image's own
 * empty data partition, labelled data. 512 MB in all, with room to grow after it. */
function internalDisk(path: string): void {
  const fat = join(work, "fat.img");
  must("mkfile", ["-n", "64m", fat]);
  const raw = ["-imagekey", "diskimage-class=CRawDiskImage"];
  let dev = must("hdiutil", ["attach", "-nomount", ...raw, fat]).trim().split(/\s+/)[0];
  must("newfs_msdos", ["-F", "32", "-v", "SYSTEM", dev]);
  must("hdiutil", ["detach", dev]);
  const at = join(work, "fat");
  mkdirSync(at);
  dev = must("hdiutil", ["attach", ...raw, "-nobrowse", "-mountpoint", at, fat]).trim().split(/\s+/)[0];
  writeFileSync(join(at, "wifi.txt"), "ssid=NotOurs\npassword=not-our-password\n");
  must("hdiutil", ["detach", dev]);

  const data = readFileSync(join(OUT, "data.ext4"));
  const parts = [
    { type: 0x0c, start: 1 * MB, bytes: readFileSync(fat) },
    { type: 0x83, start: 65 * MB, bytes: data },
  ];
  const mbr = Buffer.alloc(SECTOR);
  parts.forEach((p, i) => {
    const e = 446 + i * 16;
    mbr[e + 4] = p.type;
    mbr.writeUInt32LE(p.start / SECTOR, e + 8);
    mbr.writeUInt32LE(p.bytes.length / SECTOR, e + 12);
  });
  mbr.writeUInt16LE(0xaa55, 510);
  const fd = openSync(path, "w");
  writeSync(fd, mbr, 0, SECTOR, 0);
  for (const p of parts) writeSync(fd, p.bytes, 0, p.bytes.length, p.start);
  closeSync(fd);
  truncateSync(path, 512 * MB); // an eMMC's size is a power of two
}

function sha256(path: string): Promise<string> {
  const hash = createHash("sha256");
  return new Promise((done, fail) => {
    createReadStream(path)
      .on("data", (c) => hash.update(c))
      .on("end", () => done(hash.digest("hex")))
      .on("error", fail);
  });
}

async function freePort(): Promise<number> {
  const srv = createServer();
  await new Promise<void>((done) => srv.listen(0, "127.0.0.1", done));
  const addr = srv.address();
  await new Promise((done) => srv.close(done));
  if (addr === null || typeof addr === "string") throw new Error("no port");
  return addr.port;
}

const stick = join(work, "stick.img");
copyFileSync(IMAGE, stick, constants.COPYFILE_FICLONE);
// As a USB drive bigger than the image is: /data should grow to fill it.
truncateSync(stick, statSync(stick).size + 1024 * MB);
const inside = join(work, "inside.img");
internalDisk(inside);
const before = await sha256(inside);
const vars = join(work, "vars.fd");
copyFileSync(join(qemuShare, "edk2-i386-vars.fd"), vars);
const port = await freePort();
const monitor = join(work, "qmp");

const qemu = spawn(
  "qemu-system-x86_64",
  [
    ...["-M", "q35", "-accel", "tcg,thread=multi", "-cpu", "Denverton-v2", "-smp", "4", "-m", "3G"],
    ...["-drive", `if=pflash,format=raw,readonly=on,file=${join(qemuShare, "edk2-x86_64-code.fd")}`],
    ...["-drive", `if=pflash,format=raw,file=${vars}`],
    ...["-device", "qemu-xhci,id=xhci"],
    ...["-drive", `if=none,id=stick,format=raw,file=${stick}`],
    ...["-device", "usb-storage,bus=xhci.0,drive=stick,removable=on,bootindex=1"],
    ...["-drive", `if=none,id=inside,format=raw,file=${inside}`],
    ...["-device", "sdhci-pci", "-device", "emmc,drive=inside"],
    ...["-vga", "none", "-device", "VGA,edid=on,xres=1360,yres=768", "-display", "none"],
    ...["-device", "usb-kbd,bus=xhci.0", "-device", "usb-tablet,bus=xhci.0"],
    ...["-netdev", `user,id=net0,hostfwd=tcp:127.0.0.1:${port}-:22`, "-device", "e1000e,netdev=net0"],
    ...["-serial", `file:${join(OUT, "smoke-serial.log")}`],
    ...["-qmp", `unix:${monitor},server=on,wait=off`],
  ],
  { stdio: ["ignore", "ignore", "pipe"], detached: keep },
);
let qemuStderr = "";
qemu.stderr?.on("data", (c: Buffer) => (qemuStderr += c.toString()));
let exited = false;
qemu.on("exit", () => (exited = true));

const ssh = [
  ...["-i", join(OUT, "../dev-key"), "-p", String(port), "-o", "IdentitiesOnly=yes", "-o", "BatchMode=yes"],
  ...["-o", "ConnectTimeout=20", "-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null"],
  ...["-o", "LogLevel=ERROR", "root@127.0.0.1"],
];
async function guest(command: string, timeoutMs = 90_000): Promise<string> {
  return (await runAsync("ssh", [...ssh, command], { timeoutMs })).stdout.trim();
}
const sessionLog = () => guest("cat /data/log/session.log.1 /data/log/session.log 2>/dev/null");

/** Ask until `ok` says yes or the time is up; the last answer either way. */
async function until(ask: () => Promise<string>, ok: (s: string) => boolean, ms: number): Promise<string> {
  const end = Date.now() + ms;
  for (;;) {
    const got = await ask();
    if (ok(got) || Date.now() > end || exited) return got;
    await sleep(3000);
  }
}

const key = (qcode: string) => ({ execute: "send-key", arguments: { keys: [{ type: "qcode", data: qcode }] } });
const pointer = (x: number, y: number, size: { w: number; h: number }) => ({
  execute: "input-send-event",
  arguments: {
    events: [
      { type: "abs", data: { axis: "x", value: Math.round((x * 32767) / size.w) } },
      { type: "abs", data: { axis: "y", value: Math.round((y * 32767) / size.h) } },
    ],
  },
});
const button = (down: boolean) => ({
  execute: "input-send-event",
  arguments: { events: [{ type: "btn", data: { down, button: "left" } }] },
});

const checks: Check[] = [];
const check = (name: string, ok: boolean, detail: string) => {
  checks.push({ name, ok, detail });
  console.log(`${ok ? "ok  " : "FAIL"}  ${name}: ${detail}`);
};
const plain = (s: string) => s.replaceAll(/\x1b\[[0-9;]*m/g, "");

async function run(): Promise<void> {
  const started = Date.now();
  const since = () => `${Math.round((Date.now() - started) / 1000)} s`;
  if (entry > 0) {
    // GRUB waits 3 s; keep pressing until it's had a chance to see one. An arrow
    // stops its countdown, then the rest of the way down, and Enter.
    await sleep(2000);
    for (let i = 0; i < 40 && !exited; i++) {
      await qmp(monitor, [key("up")]).catch(() => undefined);
      await sleep(500);
    }
    for (let i = 0; i < entry; i++) {
      await qmp(monitor, [key("down")]);
      await sleep(500);
    }
    await screendump(monitor, join(OUT, "smoke-grub.png"));
    await qmp(monitor, [key("ret")]);
  }
  const cmdline = await until(() => guest("cat /proc/cmdline", 30_000), (s) => s.includes("root="), BOOT_MS);
  check("starts from GRUB, and answers over SSH", cmdline.includes("root=PARTUUID="), `${cmdline || "no answer"} (${since()})`);
  if (!cmdline) return;

  const flags = await guest("grep -m1 ^flags /proc/cpuinfo");
  check("on a CPU without AVX", flags.includes("sse4_2") && !/\bavx/.test(flags), await guest("grep -m1 'model name' /proc/cpuinfo"));

  const mounts = await guest("cat /proc/mounts");
  const data = /^\/dev\/(\w+) \/data ext4 rw/m.exec(mounts)?.[1] ?? "";
  const bus = await guest(`readlink -f /sys/class/block/${data || "none"}`);
  check("/data is on the USB drive", bus.includes("/usb") && data.endsWith("4"), `${data} at ${bus}`);
  const emmc = await guest("ls -d /sys/class/block/mmcblk0p*");
  check("the internal eMMC is there to be left alone", emmc.includes("mmcblk0p2"), emmc.replaceAll("\n", " "));
  check("nothing on it is mounted", !mounts.includes("mmcblk"), "no mmcblk in /proc/mounts");
  const grown = Number(await guest("df -m /data | awk 'NR == 2 { print $2 }'"));
  check("/data grew to fill the drive", grown > 1100, `${grown} MB (256 in the image)`);

  let log = plain(await until(sessionLog, (s) => FIRST_FRAME.test(s), 5 * 60_000));
  check("the compositor's first frame", FIRST_FRAME.test(log), /kms: .* @ .*/.exec(log)?.[0] ?? "none");

  for (const app of APPS) await guest(`osctl app launch ${app}`);
  const opened = (s: string) => new Set(openedWindows(plain(s)).map((w) => w.app));
  log = plain(await until(sessionLog, (s) => APPS.every((a) => opened(s).has(a)), 4 * 60_000));
  for (const app of APPS) check(`${app} opens a window`, opened(log).has(app), opened(log).has(app) ? "yes" : "no");
  await sleep(15_000);
  if (screenshot) await screendump(monitor, screenshot);

  // Drag the last window by its title bar, then Alt+Tab.
  const size = screenSize(log);
  const top = openedWindows(log).at(-1);
  if (size && top) {
    const from = { x: top.x + Math.min(150, top.w / 2), y: top.y + 18 };
    const moves = [1, 2, 3, 4, 5, 6].map((i) => pointer(from.x + 10 * i, from.y + 8 * i, size));
    for (const e of [pointer(from.x, from.y, size), button(true), ...moves, button(false)]) {
      await qmp(monitor, [e]);
      await sleep(300);
    }
    await qmp(monitor, [
      { execute: "send-key", arguments: { keys: [{ type: "qcode", data: "alt" }, { type: "qcode", data: "tab" }] } },
    ]);
    log = plain(await until(sessionLog, (s) => /wm: dropped window[\s\S]*wm: raised window/.test(plain(s)), 60_000));
  }
  check("a window dragged with the pointer", /wm: dropped window/.test(log), /wm: dropped window.*/.exec(log)?.[0] ?? "no");
  check("Alt+Tab raises another", /wm: raised window \d+ from the keyboard/.test(log), "from the keyboard");

  const gaveUp = log.split("\n").filter((l) => /not restarting it/.test(l));
  check("session gave up on no service", gaveUp.length === 0, gaveUp.join("; ") || "none");
  const traps = await guest("dmesg | grep -iE 'invalid opcode|segfault|general protection|Oops|BUG:'");
  check("no crashes in the kernel log", traps === "", traps || "none");
  writeFileSync(join(OUT, "smoke-dmesg.log"), await guest("dmesg"));
  writeFileSync(join(OUT, "smoke-session.log"), log);
  if (!keep) await guest("sync; poweroff");
}

try {
  await run();
} catch (e) {
  check("the test itself", false, (e as Error).message);
}
if (keep && !exited) {
  console.log(`QEMU (pid ${qemu.pid}) still runs: ssh ${ssh.map((a) => (a.includes(" ") ? `'${a}'` : a)).join(" ")}\nFiles: ${work}`);
  process.exit(0);
}
for (let i = 0; i < 60 && !exited; i++) await sleep(1000);
if (!exited) qemu.kill();
await sleep(500);
check("the internal disk is unchanged, byte for byte", (await sha256(inside)) === before, `sha256 ${before.slice(0, 16)}…`);
rmSync(work, { recursive: true, force: true });
const failed = checks.some((c) => !c.ok);
if (failed && qemuStderr) console.error(qemuStderr.trimEnd());
console.log(failed ? "PC image test failed (logs: image/output/x86_64/smoke-*.log)" : "PC image test passed");
process.exit(failed ? 1 : 0);
