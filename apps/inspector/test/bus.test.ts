import assert from "node:assert/strict";
import { test } from "node:test";

import type { InspectWindow, TapAppEvent } from "@idealos/sdk";
import {
  append,
  arrow,
  detail,
  EVERY_PEER,
  kept,
  latency,
  MAX_ROWS,
  noBusReason,
  outcome,
  peers,
  rowColor,
  size,
  toRow,
  what,
  type BusRow,
  type Waiting,
} from "../src/bus.ts";

const win = (owner?: string): InspectWindow => ({
  window: 1,
  owner,
  title: "t",
  rect: { x: 0, y: 0, w: 1, h: 1 },
  workspace: 0,
  active: false,
  memory: { nodes: 0, buffer: 0, images: 0, surfaces: 0 },
});

const ev = (e: Partial<TapAppEvent>): TapAppEvent => ({ dir: "out", conn: 4, kind: "request", peer: "db", bytes: 2, ...e });

test("only apps' traffic can be followed", () => {
  assert.equal(noBusReason(win("org.idealos.notes")), "");
  assert.match(noBusReason(win("conn:4")), /run by hand/);
  assert.match(noBusReason(win()), /system service/);
  assert.match(noBusReason(undefined), /No other windows/);
});

test("an answer is timed from its request, and a stream's parts too", () => {
  const waiting: Waiting = new Map();
  toRow(ev({ id: 7, method: "query" }), 0, 1000, waiting);
  // Another connection's request 7 is another request.
  toRow(ev({ id: 7, conn: 5 }), 1, 1010, waiting);
  const answer = toRow(ev({ dir: "in", kind: "response", id: 7, ok: true }), 2, 1042, waiting);
  assert.equal(answer.latency_ms, 42);
  assert.equal(waiting.size, 1, "answered, so no longer waiting");
  // A late second answer has no request to time from.
  assert.equal(toRow(ev({ dir: "in", kind: "response", id: 7 }), 3, 1100, waiting).latency_ms, undefined);

  toRow(ev({ id: 8, stream: true }), 4, 2000, waiting);
  assert.equal(toRow(ev({ dir: "in", kind: "stream", id: 8 }), 5, 2005, waiting).latency_ms, 5);
  assert.equal(toRow(ev({ dir: "in", kind: "stream", id: 8 }), 6, 2050, waiting).latency_ms, 50);
  toRow(ev({ kind: "cancel", id: 8 }), 7, 2060, waiting);
  assert.equal(toRow(ev({ dir: "in", kind: "stream", id: 8 }), 8, 2070, waiting).latency_ms, undefined);
  // Publishes have no id and nothing to pair.
  const p = toRow(ev({ dir: "in", kind: "publish", topic: "app.x" }), 9, 3000, waiting);
  assert.deepEqual([p.seq, p.at_ms, p.latency_ms], [9, 3000, undefined]);
});

test("rows append, keeping the newest", () => {
  const row = (seq: number): BusRow => ({ ...ev({}), seq, at_ms: 0 });
  const many = Array.from({ length: MAX_ROWS }, (_, i) => row(i));
  const after = append(many, [row(MAX_ROWS)]);
  assert.equal(after.length, MAX_ROWS);
  assert.equal(after[0].seq, 1);
  assert.equal(append(many, []), many);
});

test("the peer filter and search pick rows", () => {
  const rows: BusRow[] = [
    { ...ev({ peer: "db", method: "query", body: '{"type":"Note"}' }), seq: 0, at_ms: 0 },
    { ...ev({ peer: "compositor", method: "commit" }), seq: 1, at_ms: 0 },
    { ...ev({ peer: "db", dir: "in", kind: "publish", topic: "db.live.3" }), seq: 2, at_ms: 0 },
  ];
  assert.deepEqual(peers(rows), [EVERY_PEER, "compositor", "db"]);
  assert.deepEqual(
    rows.filter((r) => kept(r, "db", "")).map((r) => r.seq),
    [0, 2],
  );
  assert.deepEqual(
    rows.filter((r) => kept(r, EVERY_PEER, "NOTE")).map((r) => r.seq),
    [0],
    "body, any case",
  );
  assert.deepEqual(
    rows.filter((r) => kept(r, EVERY_PEER, "live")).map((r) => r.seq),
    [2],
    "topic",
  );
});

test("a row reads as which way, what, and how it went", () => {
  assert.equal(arrow(ev({})), "→");
  assert.equal(arrow(ev({ dir: "in" })), "←");
  assert.equal(what(ev({ method: "watch", stream: true, id: 3 })), "watch (streamed) #3");
  assert.equal(what(ev({ kind: "publish", topic: "app.x.changed" })), "publish app.x.changed");
  assert.equal(what(ev({ dir: "in", kind: "response", id: 3 })), "response #3");
  assert.equal(outcome(ev({ ok: true })), "ok");
  assert.equal(outcome(ev({ ok: false, error: { code: "timeout", message: "late" } })), "timeout");
  assert.equal(outcome(ev({})), "");
  assert.equal(rowColor(ev({ ok: false })), "$danger");
  assert.equal(rowColor(ev({})), "$accent");
  assert.equal(rowColor(ev({ dir: "in" })), "$text");
  assert.deepEqual([size(512), size(4300), size(1_400_000)], ["512 B", "4.2 KB", "1.3 MB"]);
  assert.deepEqual([latency(undefined), latency(12)], ["", "12 ms"]);
});

test("the detail shows the body whole, cut, or not at all", () => {
  const row = (e: Partial<TapAppEvent>): BusRow => ({ ...ev(e), seq: 0, at_ms: 0 });
  const whole = detail(row({ body: '{"a":1}' }));
  assert.match(whole, /^Sent to db · connection 4 · 2 B\n/);
  assert.match(whole, /\{\n {2}"a": 1\n\}/);
  const cut = detail(row({ body: '{"a":"xx', truncated: true, bytes: 9000 }));
  assert.match(cut, /Only its start; the whole is 8\.8 KB:\n\{"a":"xx$/);
  assert.match(detail(row({ redacted: true, peer: "secrets" })), /without its body/);
  assert.match(detail(row({ dir: "in", ok: false, error: { code: "timeout", message: "late" }, fds: 1 })), /^From db · connection 4 · 2 B · 1 descriptor\ntimeout: late\nNo body\.$/);
  assert.match(detail({ ...row({ dir: "in" }), latency_ms: 30 }), /30 ms after its request/);
});
