// Put the PC image to sleep in QEMU and take its USB drive away, in the ways a real one
// goes missing, and check what Moxon does when it wakes (crates/drive-guard, #1785):
//
//  - the drive stayed, or is back before the wake or a second after it: nothing happens
//  - back 6 s after, when the kernel has given up on it: the message, and Enter restarts
//  - never back: the message, and a click on its button, or the power button, restarts
//  - gone at a look at the battery with the lid closed: it turns off after 3 minutes
//
//   node tools/x86-wake-smoke.ts [--image IMG] [--session FILE] [--shots DIR] [--only NAME]
//
// Another system is first in the boot order, as Windows is on a laptop, so a restart has
// to ask the firmware for Moxon without the drive. Before each sleep the kernel's caches
// are dropped: whatever the message needs has to be in memory for good. --session puts
// another build of session on the scratch copy first. KEY is the image's dev key.
// The PC is emulated, so all of it takes about half an hour. It can't say how a real
// drive, its port or its firmware behave.
import { spawn } from "node:child_process";
import { closeSync, constants, copyFileSync, existsSync, mkdirSync, mkdtempSync, openSync, readFileSync, rmSync, statSync, truncateSync, writeFileSync, writeSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { qmp, screendump, suspended } from "./qmp.ts";
import { runAsync } from "./run-async.ts";
import { freePort, MB, OTHER, otherSystem } from "./x86-disks.ts";

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
const value = (name: string) => (args.includes(name) ? args[args.indexOf(name) + 1] : undefined);
const image = resolve(value("--image") ?? join(REPO, "image/output/x86_64/moxon-x86_64.img"));
const newSession = value("--session");
const shots = value("--shots");
const only = value("--only");
const KEY = process.env.KEY ?? join(REPO, "image/output/dev-key");
const share = ["/opt/homebrew/share/qemu", "/usr/local/share/qemu", "/usr/share/qemu"].find((d) =>
  existsSync(join(d, "edk2-x86_64-code.fd")),
);
if (!existsSync(image) || !existsSync(KEY) || !share) {
  console.error("Needs QEMU, a PC image (tools/build-image x86_64, or --image) and its dev key (KEY)");
  process.exit(2);
}
if (shots) mkdirSync(shots, { recursive: true });

const sleep = (ms: number) => new Promise((done) => setTimeout(done, ms));
const work = mkdtempSync(join(tmpdir(), "iw-"));
const stick = join(work, "stick.img");
copyFileSync(image, stick, constants.COPYFILE_FICLONE);
truncateSync(stick, statSync(stick).size + 512 * MB);
const other = join(work, "other.img");
otherSystem(work, other, join(dirname(image), "efi-part/EFI/BOOT/bootx64.efi"));
const vars = join(work, "vars.fd");
copyFileSync(join(share, "edk2-i386-vars.fd"), vars);
const serial = join(work, "serial.log");
const monitor = join(work, "qmp");
const port = await freePort();

/** The PC's memory is this file, so that the test can close the lid: it's closed while
 * the byte at LID, in a part of memory Linux leaves alone, is SHUT. It lasts through
 * sleep, which resets every device. */
const memory = join(work, "memory");
const LID = 0x500;
const SHUT = 0xc5;
function lid(closed: boolean): void {
  const fd = openSync(memory, "r+");
  writeSync(fd, Buffer.from([closed ? SHUT : 0]), 0, 1, LID);
  closeSync(fd);
}

/** The firmware table with that lid. In ASL:
 *   Scope (\_SB) { Device (LID0) {
 *     Name (_HID, EisaId ("PNP0C0D"))
 *     OperationRegion (LMEM, SystemMemory, 0x500, 1)
 *     Field (LMEM, ByteAcc, NoLock, Preserve) { LBYT, 8 }
 *     Method (_LID) { Return (LNotEqual (LBYT, 0xC5)) } } } */
function lidTable(path: string): void {
  const name = (s: string) => [...Buffer.from(s, "latin1")];
  // A package's length counts its own bytes: one, or two from 64 on.
  const sized = (op: number[], body: number[]) => {
    const n = body.length + 1;
    return n < 64 ? [...op, n, ...body] : [...op, 0x40 | ((n + 1) & 15), (n + 1) >> 4, ...body];
  };
  const hid = [0x08, ...name("_HID"), 0x0c, 0x41, 0xd0, 0x0c, 0x0d];
  const region = [0x5b, 0x80, ...name("LMEM"), 0, 0x0b, LID & 255, LID >> 8, 0x01];
  const field = sized([0x5b, 0x81], [...name("LMEM"), 0x01, ...name("LBYT"), 8]);
  const method = sized([0x14], [...name("_LID"), 0, 0xa4, 0x92, 0x93, ...name("LBYT"), 0x0a, SHUT]);
  const device = sized([0x5b, 0x82], [...name("LID0"), ...hid, ...region, ...field, ...method]);
  writeFileSync(path, Buffer.from(sized([0x10], [...name("\\_SB_"), ...device])));
}
const table = join(work, "lid.aml");
lidTable(table);

const drive = { driver: "usb-storage", id: "usbstick", bus: "xhci.0", port: "1", drive: "stick", removable: true, serial: "WAKETEST01" };
const qemu = spawn(
  "qemu-system-x86_64",
  [
    ...["-M", "q35,memory-backend=ram", "-accel", "tcg,thread=multi", "-cpu", "Denverton-v2", "-smp", "4", "-m", "2G"],
    ...["-object", `memory-backend-file,id=ram,size=2G,mem-path=${memory},share=on`],
    ...["-drive", `if=pflash,format=raw,readonly=on,file=${join(share, "edk2-x86_64-code.fd")}`],
    ...["-drive", `if=pflash,format=raw,file=${vars}`, "-global", "ICH9-LPC.disable_s3=0"],
    // On its own, so that it stays when the drive is pulled out.
    ...["-blockdev", `driver=raw,node-name=stick,file.driver=file,file.filename=${stick}`],
    ...["-device", "qemu-xhci,id=xhci", "-device", `${JSON.stringify({ ...drive, bootindex: 2 })}`],
    ...["-drive", `if=none,id=other,format=raw,file=${other}`, "-device", "ide-hd,drive=other,bootindex=1"],
    ...["-vga", "none", "-device", "VGA,edid=on,xres=1360,yres=768", "-display", "none"],
    ...["-device", "usb-kbd,bus=xhci.0,port=2", "-device", "usb-tablet,bus=xhci.0,port=3"],
    ...["-netdev", `user,id=net0,hostfwd=tcp:127.0.0.1:${port}-:22`, "-device", "e1000e,netdev=net0"],
    ...["-acpitable", `sig=SSDT,rev=2,oem_id=MOXON,oem_table_id=LID,data=${table}`],
    ...["-serial", `file:${serial}`, "-qmp", `unix:${monitor},server=on,wait=off`],
  ],
  { stdio: ["ignore", "ignore", "inherit"] },
);
let exited = false;
qemu.on("exit", () => (exited = true));

const ssh = [
  ...["-i", KEY, "-p", String(port), "-o", "IdentitiesOnly=yes", "-o", "BatchMode=yes", "-o", "ConnectTimeout=20"],
  ...["-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null", "-o", "LogLevel=ERROR", "root@127.0.0.1"],
];
const guest = async (command: string, timeoutMs = 90_000) =>
  (await runAsync("ssh", [...ssh, command], { timeoutMs })).stdout.trim();
async function until(ask: () => Promise<string>, ok: (s: string) => boolean, ms: number, every = 3000): Promise<string> {
  const end = Date.now() + ms;
  for (;;) {
    const got = await ask();
    if (ok(got) || Date.now() > end || exited) return got;
    await sleep(every);
  }
}
let failed = false;
const started = Date.now();
const check = (name: string, ok: boolean, detail: string) => {
  failed ||= !ok;
  console.log(`${ok ? "ok  " : "FAIL"}  ${name}: ${detail.replaceAll("\n", " | ")} (${Math.round((Date.now() - started) / 1000)} s)`);
};

const bootId = () => guest("cat /proc/sys/kernel/random/boot_id", 30_000);
const others = () => readFileSync(serial, "latin1").split(OTHER).length - 1;
const pull = () => qmp(monitor, [{ execute: "device_del", arguments: { id: "usbstick" } }]);
const putBack = () => qmp(monitor, [{ execute: "device_add", arguments: { ...drive, bootindex: 2 } }]);
const wake = () => qmp(monitor, [{ execute: "system_wakeup" }]);

/** Wait for Moxon to be up again after boot `was`, with its desktop running. */
async function up(was: string): Promise<string> {
  const back = (id: string) => id !== "" && id !== was;
  const id = await until(async () => (others() > 0 ? "" : await bootId()), (s) => back(s) || others() > 0, 10 * 60_000);
  if (!back(id)) throw new Error(others() > 0 ? "the other system started" : "Moxon didn't start");
  const lives = "for p in session busd dbd compositor; do pidof $p >/dev/null || exit 1; done; echo well";
  await until(() => guest(lives), (s) => s === "well", 6 * 60_000);
  // Past the first drawing and its loading.
  await sleep(40_000);
  return id;
}

/** Ask session for sleep with nothing cached, and wait until it's asleep. */
async function fallAsleep(params = "{}"): Promise<void> {
  // It doesn't sleep again in the first seconds after a wake.
  await sleep(8000);
  const run = `echo 3 >/proc/sys/vm/drop_caches; osctl bus call session suspend '${params}'`;
  await guest(`(${run}) >/dev/null 2>&1 </dev/null &`);
  const fell = await until(async () => String(await suspended(monitor)), (s) => s === "true", 90_000, 300);
  if (fell !== "true") throw new Error("it didn't go to sleep");
  await sleep(2000);
}

/** Where the message's button is on the screen, or "" if it isn't there. Its orange is
 * looked for in the middle of the screen, where the desktop has none so wide. */
async function button(): Promise<string> {
  const ppm = join(work, "screen.ppm");
  await qmp(monitor, [{ execute: "screendump", arguments: { filename: ppm, format: "ppm" } }]);
  const bytes = readFileSync(ppm);
  const head = /^P6\s+(\d+)\s+(\d+)\s+255\s/.exec(bytes.subarray(0, 40).toString("latin1"));
  if (!head) return "";
  const [w, h] = [Number(head[1]), Number(head[2])];
  const at = (x: number, y: number) => head[0].length + (y * w + x) * 3;
  for (let y = Math.round(h / 4); y < h; y += 4) {
    let run = 0;
    for (let x = 0; x < w; x++) {
      const i = at(x, y);
      const orange = bytes[i] === 0xff && (bytes[i + 1] === 0xa7 || bytes[i + 1] === 0xbd);
      run = orange ? run + 1 : 0;
      if (run > 100) return `${((x - 50) / w).toFixed(4)} ${((y + 8) / h).toFixed(4)}`;
    }
  }
  return "";
}

/** Wait for the message after the wake; where its button is. */
async function message(name: string, woke: number): Promise<string> {
  if (shots) await screendump(monitor, join(shots, "before-the-message.png"));
  const at = await until(button, (s) => s !== "", 90_000, 500);
  const after = Math.round((Date.now() - woke) / 1000);
  check(`${name}: the message shows`, at !== "" && after >= 9, at ? `${after} s after the wake` : "no message");
  if (shots) await screendump(monitor, join(shots, `${name.replaceAll(/[^a-z0-9]+/g, "-")}.png`));
  if (!at) throw new Error("no message");
  return at;
}

const press = (qcode: string) =>
  qmp(monitor, [{ execute: "send-key", arguments: { keys: [{ type: "qcode", data: qcode }] } }]);
async function click(at: string): Promise<void> {
  const [x, y] = at.split(" ").map((v) => Math.round(Number(v) * 32767));
  const move = [
    { type: "abs", data: { axis: "x", value: x } },
    { type: "abs", data: { axis: "y", value: y } },
  ];
  const left = (down: boolean) => [{ type: "btn", data: { down, button: "left" } }];
  for (const events of [move, left(true), left(false)]) {
    await qmp(monitor, [{ execute: "input-send-event", arguments: { events } }]);
    await sleep(500);
  }
}

/** Sleep and wake with the drive there in time: everything goes on. */
async function goesOn(name: string, gone: boolean, backAfterMs?: number): Promise<void> {
  const was = await guest("cat /proc/sys/kernel/random/boot_id; pidof session compositor dbd");
  const said = "grep -c 'the drive answered: fine' /data/log/session.log";
  const before = Number(await guest(said));
  await fallAsleep();
  if (gone) await pull();
  await sleep(1000);
  if (gone && backAfterMs === undefined) await putBack();
  await sleep(1000);
  await wake();
  if (gone && backAfterMs !== undefined) {
    await sleep(backAfterMs);
    await putBack();
  }
  const count = await until(() => guest(said), (s) => Number(s) > before, 60_000);
  const line = await guest("grep 'the drive answered' /data/log/session.log | tail -1");
  check(`${name}: the drive is checked, and fine`, Number(count) > before, line || "not checked");
  const now = await guest("cat /proc/sys/kernel/random/boot_id; pidof session compositor dbd");
  check(`${name}: the same programs run`, now === was && was !== "", now || "no answer");
  const data = await guest("echo 3 >/proc/sys/vm/drop_caches; touch /data/awake && rm /data/awake && md5sum /usr/bin/osctl");
  check(`${name}: the drive can be read and written`, /osctl$/.test(data), data || "no");
  if (shots) await screendump(monitor, join(shots, `${name.replaceAll(/[^a-z0-9]+/g, "-")}.png`));
  check(`${name}: no message`, (await button()) === "", "none");
}

/** Moxon is back after the message's restart, with nothing on the drive damaged. */
async function restarted(name: string, was: string): Promise<void> {
  const now = await up(was);
  check(`${name}: Moxon starts again, not the other system`, now !== was, `${others()} starts of the other`);
  // The system's own partition may have noted errors: a program that reads it in the first
  // milliseconds after a wake, before the drive is opened again, can fail to. It's read-only.
  const errors = await guest("grep -H . /sys/fs/ext4/sd*/errors_count | sed 's,/sys/fs/ext4/,,; s,/errors_count,,'; grep ' /data ' /proc/mounts");
  const data = /^\/dev\/(\w+) \/data ext4 rw/m.exec(errors)?.[1] ?? "none";
  check(`${name}: /data is well`, errors.includes(`${data}:0`), errors);
}

const cases: [string, () => Promise<void>][] = [
  ["stays", () => goesOn("the drive stays", false)],
  ["before", () => goesOn("back before the wake", true)],
  ["second", () => goesOn("back a second after the wake", true, 1000)],
  [
    "late",
    async () => {
      const name = "back 6 s after the wake";
      const was = await bootId();
      await fallAsleep();
      await pull();
      await sleep(1000);
      await wake();
      const woke = Date.now();
      await sleep(6000);
      await putBack();
      await message(name, woke);
      await sleep(5000);
      check(`${name}: it doesn't go on, nor restart by itself`, (await button()) !== "", "still the message");
      await press("ret");
      await restarted(name, was);
    },
  ],
  [
    "never",
    async () => {
      const name = "never back";
      const was = await bootId();
      await fallAsleep();
      await pull();
      await sleep(1000);
      await wake();
      const at = await message(name, Date.now());
      await sleep(60_000);
      check(`${name}: the message stays`, (await button()) !== "", "a minute later");
      // Plugged in again, as the message asks.
      await putBack();
      await sleep(3000);
      await click(at);
      await restarted(name, was);
    },
  ],
  [
    "power",
    async () => {
      const name = "the power button";
      const was = await bootId();
      await fallAsleep();
      await pull();
      await sleep(1000);
      await wake();
      await message(name, Date.now());
      await putBack();
      await sleep(3000);
      await qmp(monitor, [{ execute: "system_powerdown" }]);
      await restarted(name, was);
    },
  ],
  [
    "closed",
    async () => {
      const name = "gone with the lid closed";
      lid(true);
      const shut = await guest("cat /proc/acpi/button/lid/*/state");
      check(`${name}: the lid`, /closed/.test(shut), shut || "no lid");
      // The sleep the desktop asks for, to look at the battery after a while.
      await fallAsleep('{"lid_closed": true, "wake_after": 40}');
      await pull();
      const awake = await until(async () => String(await suspended(monitor)), (s) => s === "false", 90_000, 300);
      check(`${name}: the alarm wakes it`, awake === "false", awake === "false" ? "awake" : "asleep");
      const woke = Date.now();
      await message(name, woke);
      await until(async () => "", () => exited, 6 * 60_000, 500);
      const after = Math.round((Date.now() - woke) / 1000);
      check(`${name}: it turns off after 3 minutes`, exited && after >= 180 && after < 240, exited ? `after ${after} s` : "still on");
    },
  ],
];

try {
  // The first start is the firmware's, by its order: pick the drive, as at a boot menu.
  await qmpWhenUp();
  let id = await up("");
  // What the kernel and the helper say goes to the serial port too, from the next start on:
  // with the drive gone there's no other way to hear them.
  const grub = "/mnt/EFI/BOOT/grub.cfg";
  const boot = "/dev/$(readlink -f /sys/class/block/$(sed -n 's,^/dev/\\([a-z]*\\)[0-9]* /data .*,\\1,p' /proc/mounts)1 | sed 's,.*/,,')";
  await guest(`mount -t vfat ${boot} /mnt && sed -i 's/ loglevel=4/ loglevel=4 console=ttyS0,115200 console=tty1/; s/ console=tty1 loglevel/ loglevel/' ${grub}; umount /mnt`);
  if (newSession) {
    await runAsync("sh", ["-c", `ssh ${ssh.map((a) => `'${a}'`).join(" ")} 'mkdir -p /opt/moxon/bin && cat >/opt/moxon/bin/session && chmod 755 /opt/moxon/bin/session && sync' <'${newSession}'`]);
  }
  await guest("reboot", 30_000);
  id = await up(id);
  check("the kernel's log is on the serial port", (await guest("cat /proc/cmdline")).includes("ttyS0"), "for the log");
  check("Moxon is up", id !== "", await guest("readlink /proc/$(pidof session | awk '{ print $NF }')/exe"));
  for (const [name, run] of cases) if (!only || only.split(",").includes(name)) await run();
} catch (e) {
  check("the test itself", false, (e as Error).message);
  if (shots && !exited) await screendump(monitor, join(shots, "failed.png")).catch(() => undefined);
}
if (shots) copyFileSync(serial, join(shots, "serial.log"));
if (shots && !exited) {
  const log = await guest("cat /data/log/session.log.1 /data/log/session.log; dmesg");
  if (log) writeFileSync(join(shots, "session.log"), log);
}
if (!exited) qemu.kill();
await sleep(1000);
rmSync(work, { recursive: true, force: true });
console.log(failed ? "PC wake test failed" : "PC wake test passed");
process.exit(failed ? 1 : 0);

/** QEMU answers, with the drive first for this one start. */
async function qmpWhenUp(): Promise<void> {
  const order = (n: number) => ({
    execute: "qom-set",
    arguments: { path: "/machine/peripheral/usbstick", property: "bootindex", value: n },
  });
  for (let i = 0; i < 50 && !exited; i++) {
    const ok = await qmp(monitor, [order(0), { execute: "system_reset" }]).then(
      () => true,
      () => false,
    );
    if (ok) break;
    await sleep(200);
  }
  await sleep(20_000);
  await qmp(monitor, [order(2)]);
}
