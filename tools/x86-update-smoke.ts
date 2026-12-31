// Try tools/update-pc in QEMU: start a PC from a USB drive with an older image on it,
// store a setting, a note, a Wi-Fi network and a password vault and push programs to its dev overlay as
// tools/deploy-one does, update it, and check the new version runs with all of that
// kept. Then pick the previous version in GRUB's menu and check that it still works
// with the same data, put it back with --restore, and restart into it.
//
// If OLD.img is from before the system's apps and folders were renamed (#1596, #1597),
// it also stores what a device keeps under the old ids, checks that the new version has
// all of it, once, under the new ones, that the old one still has its own after going
// back, and that updating again brings nothing back that was taken away. Last, the new
// version starts with the old one's session.conf in /data.
//
//   node tools/x86-update-smoke.ts --old OLD.img [--images DIR]
//
// OLD.img is a whole drive's image from an earlier tools/build-image x86_64; DIR has
// the new one (image/output/x86_64). Both must take the dev key in KEY, or this
// checkout's. Works on a scratch copy. The PC is emulated: allow a quarter of an hour.
import { spawn } from "node:child_process";
import { constants, copyFileSync, existsSync, mkdtempSync, rmSync, statSync, truncateSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { qmp, screendump } from "./qmp.ts";
import { runAsync } from "./run-async.ts";

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
const value = (name: string) => (args.includes(name) ? args[args.indexOf(name) + 1] : undefined);
const old = value("--old");
const images = resolve(value("--images") ?? join(REPO, "image/output/x86_64"));
const KEY = process.env.KEY ?? join(REPO, "image/output/dev-key");
const share = ["/opt/homebrew/share/qemu", "/usr/local/share/qemu", "/usr/share/qemu"].find((d) =>
  existsSync(join(d, "edk2-x86_64-code.fd")),
);
if (!old || !existsSync(old) || !existsSync(join(images, "rootfs.ext4")) || !existsSync(KEY) || !share) {
  console.error("usage: x86-update-smoke.ts --old OLD.img [--images DIR] (needs QEMU, and the dev key in KEY)");
  process.exit(2);
}

const sleep = (ms: number) => new Promise((done) => setTimeout(done, ms));
const work = mkdtempSync(join(tmpdir(), "iu-"));
const stick = join(work, "stick.img");
copyFileSync(old, stick, constants.COPYFILE_FICLONE);
truncateSync(stick, statSync(stick).size + 1024 * 1024 * 1024);
const vars = join(work, "vars.fd");
copyFileSync(join(share, "edk2-i386-vars.fd"), vars);
const monitor = join(work, "qmp");
const srv = createServer();
await new Promise<void>((done) => srv.listen(0, "127.0.0.1", done));
const addr = srv.address();
const port = addr !== null && typeof addr !== "string" ? addr.port : 0;
await new Promise((done) => srv.close(done));

const qemu = spawn(
  "qemu-system-x86_64",
  [
    ...["-M", "q35", "-accel", "tcg,thread=multi", "-cpu", "Denverton-v2", "-smp", "4", "-m", "3G"],
    ...["-drive", `if=pflash,format=raw,readonly=on,file=${join(share, "edk2-x86_64-code.fd")}`],
    ...["-drive", `if=pflash,format=raw,file=${vars}`],
    ...["-device", "qemu-xhci,id=xhci", "-drive", `if=none,id=stick,format=raw,file=${stick}`],
    ...["-device", "usb-storage,bus=xhci.0,drive=stick,removable=on,bootindex=1"],
    ...["-vga", "none", "-device", "VGA,edid=on,xres=1360,yres=768", "-display", "none"],
    ...["-device", "usb-kbd,bus=xhci.0", "-device", "usb-tablet,bus=xhci.0"],
    ...["-netdev", `user,id=net0,hostfwd=tcp:127.0.0.1:${port}-:22`, "-device", "e1000e,netdev=net0"],
    ...["-qmp", `unix:${monitor},server=on,wait=off`],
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
async function until(ask: () => Promise<string>, ok: (s: string) => boolean, ms: number): Promise<string> {
  const end = Date.now() + ms;
  for (;;) {
    const got = await ask();
    if (ok(got) || Date.now() > end || exited) return got;
    await sleep(3000);
  }
}
let failed = false;
const started = Date.now();
const check = (name: string, ok: boolean, detail: string) => {
  failed ||= !ok;
  console.log(`${ok ? "ok  " : "FAIL"}  ${name}: ${detail.replaceAll("\n", " | ")} (${Math.round((Date.now() - started) / 1000)} s)`);
};
const key = (data: string) => ({ execute: "send-key", arguments: { keys: [{ type: "qcode", data }] } });

const slot = (cmdline: string) => /root=PARTUUID=[-0-9a-f]*([ab]) /.exec(cmdline)?.[1] ?? "";
/** Wait for slot `want` to be up, with its desktop drawn and its database answering. */
async function up(want: string, name: string, notBoot = ""): Promise<string> {
  const id = await until(
    () => guest("cat /proc/sys/kernel/random/boot_id", 30_000),
    (s) => s !== "" && s !== notBoot,
    10 * 60_000,
  );
  const cmdline = await guest("cat /proc/cmdline");
  check(`${name} starts`, id !== "" && id !== notBoot && slot(cmdline) === want, cmdline || "no answer");
  if (slot(cmdline) !== want) throw new Error("not the slot expected");
  const lives = 'for p in session busd dbd compositor; do pidof $p >/dev/null || exit 1; done; osctl db query \'{"type":"App","limit":1}\' && echo well';
  const well = await until(() => guest(lives), (s) => s.endsWith("well"), 6 * 60_000);
  check(`${name}: its services run and the database answers`, well.endsWith("well"), well.endsWith("well") ? "yes" : well || "no");
  return id;
}
/** What must survive: the setting and note by their contents, and files by checksum. */
const kept = () =>
  guest(
    `osctl db query '{"type":"Setting","where":{"key":"test.update"}}' | grep -o 'kept-setting' | head -1
     osctl db query '{"type":"Note"}' | grep -o 'kept-note' | head -1
     cd /data && find etc -type f | sort | xargs sha256sum | sha256sum
     ls /data/etc/NetworkManager/system-connections`,
  );
/** Unlock the password vault, which starts locked: only its own passphrase reads it. */
const PASSPHRASE = "only for this test";
const vault = (sub: string) => guest(`printf '${PASSPHRASE}\\n${PASSPHRASE}\\n' | osctl passwords ${sub} 2>&1; osctl passwords status`);
async function unlocks(name: string): Promise<void> {
  const wrong = await guest("echo not-this-one | osctl passwords unlock 2>&1");
  check(`${name} refuses another passphrase`, /wrong|not/i.test(wrong) && !/^unlocked/m.test(wrong), wrong);
  const said = await vault("unlock");
  check(`${name} opens the password vault`, /unlocked/.test(said), said);
}
/** The name of the running system's own folders, and how its apps' ids start. */
const names = async () =>
  (await guest("[ -d /usr/libexec/moxon ] && [ ! -L /usr/libexec/moxon ] && echo moxon")) === "moxon"
    ? { dir: "moxon", ids: "org.moxon-os." }
    : { dir: "idealos", ids: "org.idealos." };
/** What a device keeps by the ids of the system's apps, as counts to compare. */
async function byId(ids: string): Promise<Record<string, number>> {
  const query = (type: string, where: object) => `osctl db query '${JSON.stringify({ type, where })}'`;
  // In one connection: the image's SSH server turns away several made at once.
  const parts = {
    settings: [query("Setting", { key: `${ids}editor.test` }), "kept-key"],
    sheets: [query("StyleSheet", { target: `app:${ids}notes` }), "kept-css"],
    widgets: [query("Widget", { app: `${ids}widgets` }), "kept-widget"],
    // To read a document opened in it: an app's own are granted again at every start.
    grants: [`osctl perm list ${ids}editor`, '"by":"session"'],
    alarms: ["cat /data/sched/wakeups.json", `"${ids}clock": {`],
    apps: [query("App", { id: `${ids}notes` }), `"id":"${ids}notes"`],
    running: ["ps -o args | grep '^[^ ]*app-host'", `--app ${ids}notes`],
  };
  const said = (await guest(Object.values(parts).map(([command]) => command).join("; echo =next=; "))).split("=next=");
  return Object.fromEntries(Object.entries(parts).map(([name, [, part]], i) => [name, (said[i] ?? "").split(part ?? "").length - 1]));
}
/** Check that it's `want`, giving the apps a few minutes to be installed and open. */
async function checkById(name: string, ids: string, want: Record<string, number>): Promise<void> {
  const [now, wanted] = [async () => JSON.stringify(await byId(ids)), JSON.stringify(want)];
  const got = await until(now, (s) => s === wanted, 3 * 60_000);
  check(name, got === wanted, got);
}
const desktopVersion = async () =>
  guest(`readlink /proc/$(pidof compositor | tr ' ' '\\n' | head -1)/exe; sha256sum </usr/bin/compositor | cut -c1-12; osctl perm list ${(await names()).ids}settings | grep -c font_weight`);
const update = (...more: string[]) =>
  runAsync(join(REPO, "tools/update-pc"), ["127.0.0.1", String(port), "--images", images, ...more], {
    env: { ...process.env, KEY, KNOWN_HOSTS: join(work, "known_hosts") },
    timeoutMs: 20 * 60_000,
  });

async function run(): Promise<void> {
  let id = await up("a", "the old version");
  const was = await names();
  const renaming = was.dir === "idealos";
  await guest(`osctl db create Setting '{"key":"test.update","value":"kept-setting"}'
    osctl db create Note '{"title":"kept-note"}'
    printf '[connection]\\nid=Kept\\ntype=wifi\\n[wifi]\\nssid=Kept\\n' >/data/etc/NetworkManager/system-connections/Kept.nmconnection
    chmod 600 /data/etc/NetworkManager/system-connections/Kept.nmconnection
    mkdir -p /opt/${was.dir}/bin; cp /usr/bin/compositor /opt/${was.dir}/bin/
    echo >>/opt/${was.dir}/apps/settings/package.json
    cp /etc/${was.dir}/session.conf /data/old-session.conf; sync`);
  const setUp = await vault("setup");
  check("a password vault is set up", /unlocked/.test(setUp), setUp);
  const every = { settings: 1, sheets: 1, widgets: 2, grants: 1, alarms: 1, apps: 1, running: 1 };
  if (renaming) {
    const alarm = { apps: { "org.idealos.clock": { set: { wake: { at: Date.now() + 9e9 } } } } };
    // Its apps are installed a while after its services answer.
    const notes = `osctl app list | grep -c org.idealos.notes`;
    await until(() => guest(notes), (s) => Number(s) > 0, 5 * 60_000);
    const said = await guest(`exec 2>&1; osctl db create Setting '{"key":"org.idealos.editor.test","value":"kept-key"}'
      osctl db create StyleSheet '{"target":"app:org.idealos.notes","css":"/* kept-css */"}'
      for x in 900 1000; do osctl db create Widget '{"app":"org.idealos.widgets","kind":"digital","x":'$x',"y":500,"settings":{"t":"kept-widget"}}'; done
      osctl app open $(osctl db create TextDocument '{"title":"kept-text","body":"kept"}' | grep -o '"id": *"[^"]*"' | head -1 | cut -d'"' -f4)
      echo '${JSON.stringify(alarm, null, 1).replaceAll("\n", "")}' >/data/sched/wakeups.json
      osctl app launch org.idealos.notes; sync`);
    if (/^osctl:/m.test(said)) console.log(said);
    await checkById("something is stored under each old id, and Notes is open", "org.idealos.", every);
    await sleep(5000); // Which apps are open is written once it has settled.
    await guest("sync");
  }
  const before = await kept();
  check("a setting, a note and a Wi-Fi network are stored", /kept-setting[\s\S]*kept-note[\s\S]*Kept/.test(before), before);
  const oldVersion = await desktopVersion();

  const r = await update();
  check("tools/update-pc", r.status === 0, r.stdout.trim() + r.stderr.trim());
  if (r.status !== 0) return;
  check("the running version is untouched", (await kept()) === before, "the same data");
  await guest("sync; (sleep 1; reboot) >/dev/null 2>&1 &");
  id = await up("b", "the new version", id);
  await sleep(20_000);
  let now = await kept();
  check("the new version has the data", now === before, now);
  await unlocks("the new version");
  const newVersion = await desktopVersion();
  check(
    "it runs its own programs, not the trial ones",
    newVersion.startsWith("/usr/bin/compositor") && newVersion !== oldVersion,
    `${oldVersion} -> ${newVersion}`,
  );
  if (renaming) {
    await checkById("all of it is there under the new ids, and Notes opened again", "org.moxon-os.", every);
    await checkById("the old is kept, but for the apps", "org.idealos.", { ...every, apps: 0, running: 0 });
    await guest(`osctl db delete $(osctl db query '{"type":"Widget","where":{"app":"org.moxon-os.widgets","x":900}}' | grep -o '"id":"[^"]*"' | tail -1 | cut -d'"' -f4); sync`);
  }
  check("its Settings may save the font weight", newVersion.endsWith("\n1"), newVersion.split("\n").at(-1) ?? "");
  await guest(`osctl db create Palette '{"name":"New kind","colors":[{"color":"#339af0"}]}'; osctl db create Note '{"title":"made-by-new"}'; sync`);
  await screendump(monitor, join(images, "update-new.png"));

  // Back to the old one, by GRUB's menu: Up stops its countdown, then one down.
  await guest("sync; (sleep 1; reboot) >/dev/null 2>&1 &");
  await until(() => guest("true && echo up", 5000), (s) => s === "", 90_000);
  for (let i = 0; i < 50 && !exited; i++) {
    await qmp(monitor, [key("up")]).catch(() => undefined);
    await sleep(500);
  }
  await screendump(monitor, join(images, "update-menu.png"));
  await qmp(monitor, [key("down")]);
  await sleep(500);
  await qmp(monitor, [key("ret")]);
  id = await up("a", "the previous version, picked in the menu", id);
  await sleep(20_000);
  now = await kept();
  check("it still has the data", now === before, now);
  const made = await guest(`osctl db query '{"type":"Note"}' | grep -o made-by-new | head -1`);
  check("and what the new version added", made === "made-by-new", made || "missing");
  await unlocks("the previous version");
  const gave = await guest("grep -h 'not restarting it' /data/log/session.log");
  check("session gave up on no service", gave === "", gave || "none");
  // Its open windows are the new version's, whose Notes it has too: only here is it there twice.
  if (renaming) await checkById("everything is there under its old id", "org.idealos.", { ...every, running: 0 });
  await screendump(monitor, join(images, "update-previous.png"));

  const back = await update("--restore");
  check("tools/update-pc --restore", back.status === 0, back.stdout.trim() + back.stderr.trim());
  await guest("sync; (sleep 1; reboot) >/dev/null 2>&1 &");
  id = await up("a", "the restored version, without the menu", id);
  const restored = await desktopVersion();
  check("with its trial programs again", restored.startsWith(`/opt/${was.dir}/bin/compositor`), restored);
  check("and the data", (await kept()) === before, "the same");
  if (!renaming) return;

  const again = await update();
  check("tools/update-pc again", again.status === 0, again.stdout.trim() + again.stderr.trim());
  await guest("cp /data/old-session.conf /data/session.conf; sync; (sleep 1; reboot) >/dev/null 2>&1 &");
  await up("b", "the new version again, with the old session.conf", id);
  await sleep(20_000);
  await checkById("the widget taken away stays away, and nothing is there twice", "org.moxon-os.", { ...every, widgets: 1 });
  await checkById("nor under the old ids", "org.idealos.", { ...every, apps: 0, running: 0 });
  const conf = await guest("tr '\\0' ' ' </proc/$(pidof session)/cmdline; grep -h 'not restarting it' /data/log/session.log");
  check("every service started from the old session.conf", conf.endsWith("/data/session.conf"), conf);
  const services = await guest("for p in $(sed -n 's/.*dev-exec \\([a-z-]*\\).*/\\1/p' /data/session.conf); do pidof $p >/dev/null || echo $p; done");
  check("and they're all running", services === "", services || "yes");
  check("and the data", (await kept()) === before, "the same");
}

try {
  await run();
} catch (e) {
  check("the test itself", false, (e as Error).message);
  await screendump(monitor, join(images, "update-failed.png")).catch(() => undefined);
}
if (!exited) qemu.kill();
await sleep(1000);
rmSync(work, { recursive: true, force: true });
console.log(failed ? "PC update test failed" : "PC update test passed");
process.exit(failed ? 1 : 0);
