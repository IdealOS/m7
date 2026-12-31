import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import { appNames, hostedManifest, parseArgs, sessionConf, stale } from "./hosted-session.ts";

test("session.conf runs the broker, permd before dbd, chatd-dummy, pdfd, printd, videod, feedd, weatherd, zimd, weblited, speechd, synthd, schedd, spelld, remoted, computersd, modeld, secretsd and passwordsd before sociald, devd, and the compositor through its wrapper, taking injected input", () => {
  const conf = sessionConf("/r", "/r/target/hosted", "/n/node");
  const lines = conf.split("\n").filter((l) => l && !l.startsWith("#"));
  assert.equal(lines[0], "log /r/target/hosted/session.log");
  const services = lines.slice(1).map((l) => l.split(/\s+/));
  assert.deepEqual(
    services.map((s) => s[0]),
    ["bus", "perm", "db", "audio", "mail", "chat-dummy", "chat-imessage", "chat-matrix", "bluetooth", "pdf", "print", "video", "feed", "weather", "zim", "weblite", "speech", "synth", "sched", "spell", "remote", "computers", "model", "secrets", "passwords", "social", "import", "dev", "compositor"],
  );
  assert.deepEqual(services[0], ["bus", "always", "bus=broker", "/r/target/debug/busd"]);
  for (const s of services.slice(1)) assert.equal(s[2], "bus=system", `${s[0]} gets a system connection`);
  assert.ok(services.findIndex((s) => s[0] === "perm") < services.findIndex((s) => s[0] === "db"), "grants first");
  assert.deepEqual(services.at(-1), [
    "compositor",
    "never",
    "bus=system",
    "/r/tools/hosted-compositor",
    "/r/target/debug/compositor",
    "--inject",
  ]);
  assert.deepEqual(services[4].slice(3), ["/r/target/debug/maild", "--fake"]);
  assert.deepEqual(services[5].slice(3), ["/r/target/debug/chatd-dummy"]);
  assert.deepEqual(services[6].slice(3), ["/r/target/debug/chatd-imessage"]);
  assert.deepEqual(services[7].slice(3), ["/r/target/debug/chatd-matrix", "--state", "/r/target/hosted/chat-matrix"]);
  assert.deepEqual(services[8].slice(3), ["/r/target/debug/btd", "--fake"]);
  assert.deepEqual(services[9].slice(3), ["/r/target/debug/pdfd"]);
  const at = (name: string) => services.find((s) => s[0] === name)!.slice(3);
  assert.equal(at("secrets")[0], "/r/target/debug/secretsd");
  assert.equal(at("passwords")[0], "/r/target/debug/passwordsd");
  assert.match(at("secrets")[2]!, /secrets$/, "secrets kept in the hosted directory");
  assert.deepEqual(at("social"), ["/r/target/debug/sociald"], "the real Bluesky, not --fake");
  assert.ok(services.findIndex((s) => s[0] === "secrets") < services.findIndex((s) => s[0] === "social"), "secrets first");
  assert.deepEqual(at("print"), ["/r/target/debug/printd"]);
  assert.deepEqual(at("video"), ["/r/target/debug/videod"]);
  assert.deepEqual(at("feed"), ["/r/target/debug/feedd"]);
  assert.deepEqual(at("weather"), ["/r/target/debug/weatherd"]);
  assert.deepEqual(at("zim"), ["/r/target/debug/zimd"]);
  assert.deepEqual(at("weblite"), ["/r/target/debug/weblited"]);
  assert.deepEqual(at("speech"), ["/r/target/debug/speechd"]);
  assert.deepEqual(at("synth"), ["/r/target/debug/synthd"]);
  assert.deepEqual(at("sched"), ["/r/target/debug/schedd", "--state", "/r/target/hosted/sched"]);
  assert.deepEqual(at("spell"), ["/r/target/debug/spelld", "--state", "/r/target/hosted/dictionaries"]);
  assert.deepEqual(at("remote"), ["/r/target/debug/remoted", "--state", "/r/target/hosted/remote"]);
  assert.deepEqual(at("computers"), ["/r/target/debug/computersd", "--state", "/r/target/hosted/computers"]);
  assert.deepEqual(at("model"), ["/r/target/debug/modeld"]);
  assert.deepEqual(at("import"), ["/r/target/debug/importd", "--mounts", "/r/target/hosted/import"], "network shares, no folders");
  assert.deepEqual(at("dev"), ["/r/target/debug/devd", "--repo", "/r", "--node", "/n/node"]);
});

test("run-hosted builds every program session.conf runs, so a fresh clone has them all", () => {
  const script = readFileSync(new URL("./run-hosted", import.meta.url), "utf8");
  const built = new Set([...script.matchAll(/-p ([\w-]+)/g)].map((m) => m[1]));
  const run = [...sessionConf("/r", "/r/target/hosted", "/n/node").matchAll(/\/r\/target\/debug\/([\w-]+)/g)].map((m) => m[1]);
  assert.ok(run.length > 20, "found the programs");
  assert.deepEqual(run.filter((name) => !built.has(name)), [], "in session.conf but not built");
});

test("with browser-host, session.conf runs the web service, which the Web app needs", () => {
  assert.equal(sessionConf("/r", "/r/target/hosted", "/n/node").includes("browser-host"), false, "only when built");
  const conf = sessionConf("/r", "/r/target/hosted", "/n/node", undefined, "/r/crates/browser-host/target/release/browser-host");
  const services = conf.split("\n").filter((l) => l && !l.startsWith("#") && !l.startsWith("log ")).map((l) => l.split(/\s+/));
  assert.deepEqual(services.find((s) => s[0] === "web"), ["web", "always", "bus=system", "/r/crates/browser-host/target/release/browser-host"]);
  assert.equal(services.at(-1)![0], "compositor", "still last");
  assert.throws(() => sessionConf("/r", "/tmp/h", "/n/node", undefined, "/my repo/browser-host"), /spaces/);
});

test("in demo mode, session.conf runs importd too, allowed the demo library's folder, no covers looked up", () => {
  const conf = sessionConf("/r", "/r/target/hosted-demo", "/n/node", "/r/target/demo-content");
  const services = conf.split("\n").filter((l) => l && !l.startsWith("#") && !l.startsWith("log ")).map((l) => l.split(/\s+/));
  const importd = services.find((s) => s[0] === "import");
  assert.deepEqual(importd, ["import", "always", "bus=system", "/r/target/debug/importd", "--dir", "/r/target/demo-content", "--mounts", "/r/target/hosted-demo/import", "--covers", "off"]);
  assert.ok(services.indexOf(importd) < services.findIndex((s) => s[0] === "compositor"), "before the compositor");
  const plain = sessionConf("/r", "/r/target/hosted").split("\n").find((l) => l.startsWith("import "))!;
  assert.equal(plain.includes("--dir"), false, "folders only in demo mode");
  assert.throws(() => sessionConf("/r", "/tmp/h", "/n/node", "/my demo"), /spaces/);
});

test("session.conf refuses paths it can't split", () => {
  assert.throws(() => sessionConf("/Users/me/my repo", "/tmp/h"), /spaces/);
  assert.throws(() => sessionConf("/r", "/tmp/my hosted"), /spaces/);
  assert.throws(() => sessionConf("/r", "/tmp/h", "/my node/bin/node"), /spaces/);
});

test("only the apps named autostart, whatever their own manifest says", () => {
  const notes = { id: "org.moxon-os.notes", name: "Notes", version: "1.0.0", autostart: true };
  assert.deepEqual(hostedManifest(notes, false), { ...notes, autostart: false });
  assert.equal(hostedManifest({ id: "a.b", name: "X", autostart: false }, true).autostart, true);
  assert.equal(notes.autostart, true, "the app's own manifest is left alone");
});

test("the command line: the APPs named autostart unless --no-autostart, which may come anywhere after DIR", () => {
  assert.deepEqual(parseArgs(["d", "notes", "music"]), { dir: "d", named: ["notes", "music"], autostart: true });
  assert.deepEqual(parseArgs(["d", "--no-autostart", "notes"]), { dir: "d", named: ["notes"], autostart: false });
  assert.deepEqual(parseArgs(["d", "notes", "--no-autostart"]), { dir: "d", named: ["notes"], autostart: false });
  assert.deepEqual(parseArgs(["d"]), { dir: "d", named: [], autostart: true });
  assert.equal(parseArgs([]), undefined, "no DIR");
  assert.equal(parseArgs(["d", "--autostart"]), undefined, "an unknown flag isn't taken for an app");
  assert.deepEqual(parseArgs(["d", "--demo", "lib", "mail"]), { dir: "d", named: ["mail"], autostart: true, demo: "lib" });
  assert.deepEqual(parseArgs(["--demo", "lib", "d", "--no-autostart"]), { dir: "d", named: [], autostart: false, demo: "lib" });
  assert.equal(parseArgs(["d", "--demo"]), undefined, "--demo needs its folder");
  assert.deepEqual(parseArgs(["d", "--web", "/b/browser-host", "web"]), { dir: "d", named: ["web"], autostart: true, web: "/b/browser-host" });
  assert.deepEqual(parseArgs(["d", "--demo", "lib", "--web", "bh"]), { dir: "d", named: [], autostart: true, demo: "lib", web: "bh" });
  assert.equal(parseArgs(["d", "--web"]), undefined, "--web needs its binary");
});

function fakeRepo(): { root: string; app: string; sdk: string; touch: (path: string, secondsAgo: number) => void } {
  const root = mkdtempSync(join(tmpdir(), "hosted-session-"));
  const app = join(root, "apps", "notes");
  const sdk = join(root, "sdk", "src");
  mkdirSync(join(app, "src"), { recursive: true });
  mkdirSync(sdk, { recursive: true });
  const now = Date.now() / 1000;
  const touch = (path: string, secondsAgo: number) => {
    writeFileSync(path, "x");
    utimesSync(path, now - secondsAgo, now - secondsAgo);
  };
  touch(join(app, "package.json"), 100);
  touch(join(app, "src", "main.ts"), 100);
  touch(join(sdk, "index.ts"), 100);
  return { root, app, sdk, touch };
}

test("an app is stale when not built, or with sources or the SDK newer than it", () => {
  const { root, app, sdk, touch } = fakeRepo();
  try {
    assert.equal(stale(app, sdk), true, "never built");
    mkdirSync(join(app, "dist"));
    touch(join(app, "dist", "sources.json"), 50);
    assert.equal(stale(app, sdk), true, "no manifest yet");
    touch(join(app, "dist", "manifest.json"), 50);
    assert.equal(stale(app, sdk), false, "built after its sources");
    touch(join(app, "src", "main.ts"), 10);
    assert.equal(stale(app, sdk), true, "a source changed");
    touch(join(app, "dist", "sources.json"), 5);
    touch(join(app, "dist", "manifest.json"), 5);
    assert.equal(stale(app, sdk), false);
    mkdirSync(join(sdk, "widgets"));
    touch(join(sdk, "widgets", "button.ts"), 1);
    assert.equal(stale(app, sdk), true, "the SDK changed, in a subfolder");
  } finally {
    rmSync(root, { recursive: true });
  }
});

test("apps are the folders with a package.json, sorted", () => {
  const { root, touch } = fakeRepo();
  try {
    const apps = join(root, "apps");
    mkdirSync(join(apps, "counter"));
    touch(join(apps, "counter", "package.json"), 0);
    mkdirSync(join(apps, "scratch"));
    touch(join(apps, "README.md"), 0);
    assert.deepEqual(appNames(apps), ["counter", "notes"]);
  } finally {
    rmSync(root, { recursive: true });
  }
});
