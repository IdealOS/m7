// The lease on a shared dev device: tools/pi-lease.sh (the part that runs on the
// device) against a temporary directory, and tools/pi-claim, pi-who, pi-release and
// _device.sh's require_lease through a stand-in for ssh. The stand-in runs only the
// lease's own commands, here; anything else a script would send the device is
// logged instead, so nothing touches a real device or this Mac.
import { test } from "node:test";
import assert from "node:assert/strict";
import { execFile, execFileSync, spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const REPO = new URL("..", import.meta.url).pathname.replace(/\/$/, "");
const LEASE = join(REPO, "tools/pi-lease.sh");
const HOST = "192.0.2.7";

interface Sandbox {
  dir: string;
  env: NodeJS.ProcessEnv;
  /** What the scripts sent the "device" other than lease commands. */
  log(): string[];
  /** The lease file's lines. */
  lines(): string[][];
}

function sandbox(body: (s: Sandbox) => void | Promise<void>) {
  return async () => {
    const dir = mkdtempSync(join(tmpdir(), "pi-lease-test-"));
    try {
      const bin = join(dir, "bin");
      mkdirSync(bin);
      // macOS has no flock(1); the device's busybox does. One process at a time here.
      if (spawnSync("sh", ["-c", "command -v flock"]).status !== 0) {
        writeFileSync(join(bin, "flock"), "#!/bin/sh\nexit 0\n");
        chmodSync(join(bin, "flock"), 0o755);
      }
      const remote = join(bin, "fake-remote");
      writeFileSync(
        remote,
        `#!/bin/sh\ncase "$1" in "set --"*) exec sh -c "$1" ;; esac\necho "$*" >>"$LOG"\ncat >/dev/null\n`,
      );
      chmodSync(remote, 0o755);
      const log = join(dir, "log");
      const leaseDir = join(dir, "lease");
      const s: Sandbox = {
        dir,
        env: {
          PATH: `${bin}:/usr/bin:/bin`,
          HOME: dir,
          DEVICE_REMOTE: remote,
          LEASE_DIR: leaseDir,
          LOG: log,
          PI_LEASE_OWNER: "me",
        },
        log: () => (existsSync(log) ? readFileSync(log, "utf8").trim().split("\n") : []),
        lines: () =>
          existsSync(join(leaseDir, "lease"))
            ? readFileSync(join(leaseDir, "lease"), "utf8")
                .trim()
                .split("\n")
                .filter((l) => l)
                .map((l) => l.split("\t"))
            : [],
      };
      await body(s);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  };
}

/** Run a command, returning its exit status and output (never throwing). */
function run(s: Sandbox, cmd: string, args: string[], env: NodeJS.ProcessEnv = {}) {
  const r = spawnSync(cmd, args, { encoding: "utf8", env: { ...s.env, ...env } });
  return { status: r.status, out: r.stdout + r.stderr };
}

/** tools/pi-lease.sh ARGS at the device time NOW. */
function lease(s: Sandbox, now: number, ...args: string[]) {
  return run(s, "/bin/sh", [LEASE, ...args], { LEASE_NOW: String(now) });
}

function tool(s: Sandbox, name: string, args: string[], env: NodeJS.ProcessEnv = {}) {
  return run(s, join(REPO, "tools", name), args, env);
}

// --- pi-lease.sh, on the device ------------------------------------------------

test(
  "a claim on a free device records owner, kind, expiry and purpose",
  sandbox((s) => {
    const r = lease(s, 1000, "claim", "a/branch", "exclusive", "30", "time dbd");
    assert.equal(r.status, 0, r.out);
    assert.deepEqual(s.lines(), [["a/branch", "exclusive", "2800", "time dbd"]]);
    assert.match(r.out, /a\/branch: exclusive, 30 min left: time dbd {2}\(you\)/);
  }),
);

test(
  "an exclusive lease refuses every other claim",
  sandbox((s) => {
    lease(s, 1000, "claim", "a", "exclusive", "30", "bench");
    for (const kind of ["exclusive", "shared"]) {
      const r = lease(s, 1000, "claim", "b", kind, "10", "look");
      assert.equal(r.status, 3, `${kind}: ${r.out}`);
      assert.match(r.out, /busy: held by\n {2}a: exclusive, 30 min left: bench/);
    }
    assert.deepEqual(
      s.lines().map((l) => l[0]),
      ["a"],
    );
  }),
);

test(
  "shared leases overlap, and keep out an exclusive one",
  sandbox((s) => {
    assert.equal(lease(s, 1000, "claim", "a", "shared", "30", "state").status, 0);
    assert.equal(lease(s, 1000, "claim", "b", "shared", "30", "shot").status, 0);
    assert.deepEqual(
      s.lines().map((l) => l[0]),
      ["a", "b"],
    );
    const r = lease(s, 1000, "claim", "c", "exclusive", "30", "deploy");
    assert.equal(r.status, 3);
    assert.match(r.out, /a: shared/);
    assert.match(r.out, /b: shared/);
    // Nor can a shared holder turn its lease exclusive while another shares it.
    assert.equal(lease(s, 1000, "claim", "a", "exclusive", "30", "deploy").status, 3);
  }),
);

test(
  "claiming again renews the lease, or changes its kind",
  sandbox((s) => {
    lease(s, 1000, "claim", "a", "shared", "10", "look");
    assert.equal(lease(s, 1300, "claim", "a", "exclusive", "20", "deploy").status, 0);
    assert.deepEqual(s.lines(), [["a", "exclusive", "2500", "deploy"]]);
  }),
);

test(
  "a lease past its time counts as free, and goes at the next change",
  sandbox((s) => {
    lease(s, 1000, "claim", "crashed", "exclusive", "1", "bench");
    assert.equal(lease(s, 1059, "claim", "b", "exclusive", "5", "deploy").status, 3);
    assert.equal(lease(s, 1060, "claim", "b", "exclusive", "5", "deploy").status, 0);
    assert.deepEqual(
      s.lines().map((l) => l[0]),
      ["b"],
    );
    assert.match(lease(s, 2000, "who").out, /free: nobody holds a lease/);
  }),
);

test(
  "release drops only the caller's lease",
  sandbox((s) => {
    lease(s, 1000, "claim", "a", "shared", "30", "x");
    lease(s, 1000, "claim", "b", "shared", "30", "y");
    assert.equal(lease(s, 1000, "release", "a").out.trim(), "released");
    assert.deepEqual(
      s.lines().map((l) => l[0]),
      ["b"],
    );
    assert.equal(lease(s, 1000, "release", "a").out.trim(), "held none");
    lease(s, 1000, "release", "b");
    assert.equal(existsSync(join(s.env.LEASE_DIR!, "lease")), false);
  }),
);

test(
  "check: an exclusive lease is good for both kinds, a shared one only for shared",
  sandbox((s) => {
    lease(s, 1000, "claim", "a", "exclusive", "30", "x");
    assert.equal(lease(s, 1000, "check", "a", "exclusive").status, 0);
    assert.equal(lease(s, 1000, "check", "a", "shared").status, 0);
    const other = lease(s, 1000, "check", "b", "shared");
    assert.equal(other.status, 3);
    assert.match(other.out, /held by\n {2}a: exclusive/);
    lease(s, 1000, "claim", "a", "shared", "30", "x");
    assert.equal(lease(s, 1000, "check", "a", "exclusive").status, 3);
    assert.equal(lease(s, 3000, "check", "a", "shared").status, 3, "expired");
  }),
);

test(
  "bad arguments are refused, and a purpose can't break the file",
  sandbox((s) => {
    assert.equal(lease(s, 1000, "claim", "a b", "exclusive", "30", "x").status, 2);
    assert.equal(lease(s, 1000, "claim", "a", "forever", "30", "x").status, 2);
    assert.equal(lease(s, 1000, "claim", "a", "exclusive", "0", "x").status, 2);
    assert.equal(lease(s, 1000, "claim", "a", "exclusive", "ten", "x").status, 2);
    assert.equal(lease(s, 1000, "steal", "a").status, 2);
    assert.equal(lease(s, 1000, "claim", "a", "exclusive", "30", "one\ttwo\nthree").status, 0);
    assert.deepEqual(s.lines(), [["a", "exclusive", "2800", "one two three"]]);
  }),
);

// --- The Mac's side, through the stand-in for ssh -----------------------------

test(
  "pi-claim, pi-who and pi-release",
  sandbox((s) => {
    const purpose = `deploy "dbd"; it's $HOME \`x\``;
    const claimed = tool(s, "pi-claim", [HOST, purpose, "--minutes", "15"]);
    assert.equal(claimed.status, 0, claimed.out);
    assert.match(claimed.out, /Claimed 192\.0\.2\.7 for me \(exclusive, 15 min\)/);
    assert.match(claimed.out, /\/data\/me\//);
    // The purpose reached the device as it was typed: nothing in it ran.
    assert.equal(s.lines()[0][3], purpose);
    assert.deepEqual(s.log(), []);

    const who = tool(s, "pi-who", [HOST]);
    assert.match(who.out, /me: exclusive, 15 min left: deploy "dbd"; it's \$HOME `x` {2}\(you\)/);

    const refused = tool(s, "pi-claim", [HOST, "look", "--shared"], { PI_LEASE_OWNER: "other" });
    assert.equal(refused.status, 3, refused.out);
    assert.match(refused.out, /is busy: held by\n {2}me: exclusive/);
    assert.match(refused.out, /--wait MINUTES/);

    assert.match(tool(s, "pi-release", [HOST]).out, /Released 192\.0\.2\.7/);
    assert.match(tool(s, "pi-release", [HOST]).out, /me held no lease/);
    assert.match(tool(s, "pi-who", [HOST]).out, /free/);
  }),
);

test(
  "pi-claim refuses bad options before reaching the device",
  sandbox((s) => {
    for (const args of [["--minutes", "0"], ["--minutes", "721"], ["--wait", "soon"], ["--exclusive"]]) {
      const r = tool(s, "pi-claim", [HOST, "x", ...args]);
      assert.equal(r.status, 2, `${args.join(" ")}: ${r.out}`);
    }
    assert.deepEqual(s.lines(), []);
  }),
);

test(
  "pi-claim --wait takes the device when its holder lets go",
  sandbox(async (s) => {
    assert.equal(tool(s, "pi-claim", [HOST, "bench"], { PI_LEASE_OWNER: "other" }).status, 0);
    const waiting = new Promise<{ code: number; out: string }>((done) => {
      execFile(
        join(REPO, "tools/pi-claim"),
        [HOST, "deploy", "--wait", "1"],
        { encoding: "utf8", env: { ...s.env, LEASE_POLL: "0.2" } },
        (err, stdout) => done({ code: err ? Number(err.code) : 0, out: stdout }),
      );
    });
    await new Promise((r) => setTimeout(r, 700));
    tool(s, "pi-release", [HOST], { PI_LEASE_OWNER: "other" });
    const r = await waiting;
    assert.equal(r.code, 0, r.out);
    assert.match(r.out, /Waiting up to 1 min/);
    assert.match(r.out, /Claimed 192\.0\.2\.7 for me/);
  }),
);

/** Source _device.sh as the guarded scripts do and call require_lease KIND. */
function requireLease(s: Sandbox, host: string, kind: string, env: NodeJS.ProcessEnv = {}) {
  return run(
    s,
    "/bin/sh",
    ["-c", `REPO='${REPO}' HOST='${host}' PORT=22; . "$REPO/tools/_device.sh"; require_lease ${kind}; echo passed`],
    env,
  );
}

test(
  "require_lease lets the holder through and stops everyone else",
  sandbox((s) => {
    const none = requireLease(s, HOST, "exclusive");
    assert.equal(none.status, 3);
    assert.match(none.out, /needs an exclusive lease, and me holds none/);
    assert.match(none.out, /tools\/pi-claim 192\.0\.2\.7 "what you're doing"/);

    tool(s, "pi-claim", [HOST, "look", "--shared"]);
    assert.equal(requireLease(s, HOST, "shared").status, 0);
    assert.equal(requireLease(s, HOST, "exclusive").status, 3, "a shared lease isn't enough");

    tool(s, "pi-claim", [HOST, "deploy"]);
    const held = requireLease(s, HOST, "exclusive");
    assert.equal(held.status, 0, held.out);
    assert.equal(held.out.trim(), "passed");
    // Another name for the same lease.
    assert.equal(requireLease(s, HOST, "exclusive", { PI_LEASE_OWNER: "someone" }).status, 3);
  }),
);

test(
  "a QEMU guest on this Mac needs no lease",
  sandbox((s) => {
    for (const host of ["localhost", "127.0.0.1"]) {
      assert.equal(requireLease(s, host, "exclusive").status, 0, host);
    }
  }),
);

test(
  "without PI_LEASE_OWNER the owner is the checkout's branch",
  sandbox((s) => {
    const branch = execFileSync("git", ["-C", REPO, "branch", "--show-current"], { encoding: "utf8" }).trim();
    const r = run(s, "/bin/sh", ["-c", `REPO='${REPO}' HOST=x PORT=22; . "$REPO/tools/_device.sh"; lease_owner`], {
      PI_LEASE_OWNER: "",
    });
    assert.equal(r.out, (branch || REPO.split("/").pop()!).replace(/[^A-Za-z0-9._/-]/g, "_"));
  }),
);

test(
  "deploy-to-pi refuses without the lease and sends the device nothing",
  sandbox((s) => {
    const r = tool(s, "deploy-to-pi", [HOST], { NO_BUILD: "1" });
    assert.equal(r.status, 3, r.out);
    assert.match(r.out, /deploy-to-pi: this uses 192\.0\.2\.7, so it needs an exclusive lease/);
    assert.deepEqual(s.log(), []);
  }),
);
