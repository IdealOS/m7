import { test } from "node:test";
import assert from "node:assert/strict";
import { runAsync } from "./run-async.ts";

test("collects output and the exit status", async () => {
  const r = await runAsync("sh", ["-c", "echo out; echo err >&2; exit 3"]);
  assert.deepEqual(r, { status: 3, stdout: "out\n", stderr: "err\n", timedOut: false });
});

// The regression: qemu-smoke ran SSH with spawnSync, so the serial console went
// unread while it waited, and QEMU (blocked writing to it) never answered.
test("other work goes on while the command runs", async () => {
  let ticks = 0;
  const tick = setInterval(() => ticks++, 10);
  await runAsync("sleep", ["0.3"]);
  clearInterval(tick);
  assert.ok(ticks >= 10, `only ${ticks} ticks while the command ran`);
});

test("kills a command that outlives its timeout", async () => {
  const started = Date.now();
  const r = await runAsync("sleep", ["10"], { timeoutMs: 100 });
  assert.equal(r.timedOut, true);
  assert.equal(r.status, null);
  assert.ok(Date.now() - started < 5000);
});

test("reports a command that can't start", async () => {
  const r = await runAsync("/nonexistent/command", []);
  assert.equal(r.status, null);
  assert.match(r.stderr, /ENOENT/);
});
