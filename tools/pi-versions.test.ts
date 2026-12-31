// tools/pi-versions.ts against a pretend device: a directory, with a stand-in for ssh
// that runs the commands there. Nothing touches a real device or this Mac's versions.
import { test } from "node:test";
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { KEEP } from "./pi-versions.ts";

const REPO = new URL("..", import.meta.url).pathname.replace(/\/$/, "");
const HOST = "192.0.2.7";

function device(body: (d: Device) => void) {
  return () => {
    const dir = mkdtempSync(join(tmpdir(), "pi-versions-"));
    try {
      body(new Device(dir));
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  };
}

class Device {
  dir: string;
  root: string;
  constructor(dir: string) {
    this.dir = dir;
    this.root = join(dir, "device");
    const bin = join(dir, "bin");
    mkdirSync(bin);
    // The device's paths moved under root; its lease always held; restarts only logged.
    const remote = `#!/bin/sh
case "$1" in
"set --"*) exit 0 ;;
*pidof*) echo restarted >>'${dir}/log'; exit 0 ;;
"sh -s") sed 's|/opt/|${this.root}/opt/|g' | sh; exit ;;
esac
cmd=$(printf '%s\\n' "$1" | sed -e 's|cd / |cd ${this.root} |' -e 's|/opt/|${this.root}/opt/|g' -e 's|/data/session.conf|${this.root}/data/session.conf|g')
echo "$1" >>'${dir}/commands'
PATH='${bin}':$PATH exec sh -c "$cmd"
`;
    const stat = `#!/bin/sh\nexec node -e 'console.log((require("fs").statSync(process.argv[1]).mode&0o777).toString(8))' "$3"\n`;
    const sum = `#!/bin/sh\nexec node -e 'const f=process.argv[1];console.log(require("crypto").createHash("sha256").update(require("fs").readFileSync(f??0)).digest("hex")+"  "+(f??"-"))' "$@"\n`;
    for (const [name, text] of Object.entries({ "fake-remote": remote, stat, sha256sum: sum })) {
      writeFileSync(join(bin, name), text);
      chmodSync(join(bin, name), 0o755);
    }
  }

  put(path: string, bytes: Buffer | string, mode = 0o644) {
    mkdirSync(dirname(join(this.root, path)), { recursive: true });
    writeFileSync(join(this.root, path), bytes);
    chmodSync(join(this.root, path), mode);
  }

  read(path: string) {
    return readFileSync(join(this.root, path));
  }

  log(name: string) {
    return existsSync(join(this.dir, name)) ? readFileSync(join(this.dir, name), "utf8") : "";
  }

  tool(...args: string[]) {
    const r = spawnSync("node", [join(REPO, "tools/pi-versions.ts"), ...args], {
      encoding: "utf8",
      env: { ...process.env, DEVICE_REMOTE: join(this.dir, "bin/fake-remote"), PI_VERSIONS_DIR: join(this.dir, "kept") },
    });
    return { status: r.status, out: r.stdout + r.stderr };
  }

  save(label: string, ...more: string[]) {
    const r = this.tool("save", HOST, "--label", label, ...more);
    assert.equal(r.status, 0, r.out);
    return r.out;
  }

  versions(): string[] {
    return this.tool("list", HOST).out.trim().split("\n").slice(0, -1).map((l) => l.split(" ")[0]!);
  }

  kept(): number {
    const objects = join(this.dir, "kept", HOST, "objects");
    return readdirSync(objects).reduce((sum, f) => sum + statSync(join(objects, f)).size, 0);
  }
}

/** A program as the next build makes it: a few bytes here and there differ. */
function rebuilt(program: Buffer): Buffer {
  const next = Buffer.from(program);
  for (let i = 0; i < 10; i++) next[Math.floor((i * next.length) / 10)]! ^= 1;
  return next;
}

test(
  "going back puts files, permissions and removals back, and can be undone",
  device((d) => {
    const old = randomBytes(300_000);
    const now = rebuilt(old);
    d.put("opt/idealos/bin/dbd", old, 0o755);
    d.put("opt/idealos/apps/old app/manifest.json", "it's old");
    d.put("opt/idealos/bin/dbd.prev", "deploy-one's copy", 0o755);
    d.put("data/session.conf", "one");
    d.save("first");
    d.put("opt/idealos/bin/dbd", now, 0o755);
    rmSync(join(d.root, "opt/idealos/apps/old app"), { recursive: true });
    d.put("opt/idealos/bin/added", "new", 0o755);
    d.put("data/session.conf", "two");

    const [first] = d.versions();
    let r = d.tool("go-back", HOST, first!);
    assert.equal(r.status, 0, r.out);
    assert.match(r.out, /session\.conf has changed since/);
    assert.ok(d.read("opt/idealos/bin/dbd").equals(old));
    assert.equal(statSync(join(d.root, "opt/idealos/bin/dbd")).mode & 0o777, 0o755);
    assert.equal(d.read("opt/idealos/apps/old app/manifest.json").toString(), "it's old");
    assert.ok(!existsSync(join(d.root, "opt/idealos/bin/added")));
    assert.ok(existsSync(join(d.root, "opt/idealos/bin/dbd.prev")), "not part of a version");
    assert.equal(d.read("data/session.conf").toString(), "two");
    assert.equal(d.log("log"), "restarted\n");

    // What was there was saved first.
    const second = d.versions()[1]!;
    r = d.tool("go-back", HOST, second);
    assert.equal(r.status, 0, r.out);
    assert.ok(d.read("opt/idealos/bin/dbd").equals(now));
    assert.equal(d.read("opt/idealos/bin/added").toString(), "new");
    assert.equal(d.tool("go-back", HOST, first!, "--session-conf").status, 0);
    assert.equal(d.read("data/session.conf").toString(), "one");
  }),
);

test(
  "older versions are kept as differences, and only the last few",
  device((d) => {
    let program: Buffer = randomBytes(1_000_000);
    const builds: Buffer[] = [];
    for (let i = 0; i < KEEP + 2; i++) {
      builds.push(program);
      d.put("opt/idealos/bin/dbd", program, 0o755);
      d.save(`build ${i}`);
      program = rebuilt(program);
    }
    assert.match(d.save("again"), /nothing to save/);
    const names = d.versions();
    assert.equal(names.length, KEEP);
    assert.ok(d.kept() < 1_100_000, `${d.kept()} bytes for ${KEEP} versions of a 1 MB program`);
    // The oldest left comes back through every difference since.
    const r = d.tool("go-back", HOST, names[0]!);
    assert.equal(r.status, 0, r.out);
    assert.ok(d.read("opt/idealos/bin/dbd").equals(builds[2]!));
  }),
);

test(
  "a deploy's own files aren't fetched back",
  device((d) => {
    const program = randomBytes(10_000);
    const built = join(d.dir, "built");
    mkdirSync(built);
    writeFileSync(join(built, "dbd"), program);
    d.put("opt/idealos/bin/dbd", program, 0o755);
    assert.match(d.save("deployed", "--have", built), /1 files, 0 fetched/);
    assert.doesNotMatch(d.log("commands"), /gzip/);
  }),
);

test(
  "a version from before the rename isn't put on a system from after it",
  device((d) => {
    d.put("opt/idealos/bin/dbd", "old", 0o755);
    d.save("before the rename");
    d.put("opt/moxon/bin/dbd", "new", 0o755);
    assert.match(d.save("after"), /1 files/);
    const [before, after] = d.versions();
    const r = d.tool("go-back", HOST, before!);
    assert.equal(r.status, 1, r.out);
    assert.match(r.out, /is for a system with \/opt\/idealos/);
    assert.equal(d.log("log"), "", "nothing restarted");
    assert.equal(d.tool("go-back", HOST, after!).status, 0);
  }),
);

test(
  "a save that fails says so and ends, so a deploy goes on",
  device((d) => {
    const started = Date.now();
    const r = d.tool("save", HOST);
    assert.equal(r.status, 1, r.out);
    assert.match(r.out, /nothing to save|No such file/);
    assert.ok(Date.now() - started < 30_000);
  }),
);

test(
  "a damaged file here is never put on the device",
  device((d) => {
    d.put("opt/idealos/bin/dbd", "good", 0o755);
    d.save("first");
    d.put("opt/idealos/bin/dbd", "newer", 0o755);
    const objects = join(d.dir, "kept", HOST, "objects");
    for (const f of readdirSync(objects)) writeFileSync(join(objects, f), "not zstd");
    const r = d.tool("go-back", HOST, d.versions()[0]!);
    assert.equal(r.status, 1, r.out);
    assert.equal(d.read("opt/idealos/bin/dbd").toString(), "newer");
    assert.equal(d.log("log"), "");
  }),
);
