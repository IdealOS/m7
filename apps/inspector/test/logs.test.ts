import assert from "node:assert/strict";
import { test } from "node:test";

import type { InspectWindow, LogRecord } from "@idealos/sdk";
import { append, appOf, clock, firstLine, kept, levelColor, MAX_RECORDS, noLogsReason } from "../src/logs.ts";

const win = (owner?: string): InspectWindow => ({
  window: 1,
  owner,
  title: "t",
  rect: { x: 0, y: 0, w: 1, h: 1 },
  workspace: 0,
  active: false,
  memory: { nodes: 0, buffer: 0, images: 0, surfaces: 0 },
});

const rec = (seq: number, level: LogRecord["level"], text = `r${seq}`): LogRecord => ({ seq, at_ms: 0, level, text });

test("a window's logs are its app's; a tool's or a service's have none", () => {
  assert.equal(appOf(win("org.idealos.notes")), "org.idealos.notes");
  assert.equal(appOf(win("conn:4")), undefined);
  assert.equal(appOf(win()), undefined);
  assert.equal(appOf(undefined), undefined);
  assert.equal(noLogsReason(win("org.idealos.notes")), "");
  assert.match(noLogsReason(win("conn:4")), /run by hand/);
  assert.match(noLogsReason(win()), /system service/);
  assert.match(noLogsReason(undefined), /No other windows/);
});

test("records append, keeping the newest", () => {
  const old = [rec(0, "info")];
  assert.deepEqual(append(old, []), old);
  assert.deepEqual(
    append(old, [rec(1, "warn")]).map((r) => r.seq),
    [0, 1],
  );
  const many = Array.from({ length: MAX_RECORDS }, (_, i) => rec(i, "info"));
  const after = append(many, [rec(MAX_RECORDS, "info")]);
  assert.equal(after.length, MAX_RECORDS);
  assert.equal(after[0].seq, 1);
  assert.equal(after[after.length - 1].seq, MAX_RECORDS);
});

test("a filter keeps its level and up, and session's notes always", () => {
  const all = [rec(0, "trace"), rec(1, "debug"), rec(2, "info"), rec(3, "print"), rec(4, "warn"), rec(5, "error"), rec(6, "session")];
  const seqs = (f: Parameters<typeof kept>[1]) => all.filter((r) => kept(r, f, "")).map((r) => r.seq);
  assert.deepEqual(seqs("Everything"), [0, 1, 2, 3, 4, 5, 6]);
  assert.deepEqual(seqs("Info and up"), [2, 3, 4, 5, 6]);
  assert.deepEqual(seqs("Warnings and errors"), [4, 5, 6]);
  assert.deepEqual(seqs("Errors"), [5, 6]);
});

test("search matches the text in any case", () => {
  assert.ok(kept(rec(0, "info", "Loaded 3 Notes"), "Everything", "notes"));
  assert.ok(!kept(rec(0, "info", "Loaded 3 Notes"), "Everything", "mail"));
  assert.ok(!kept(rec(0, "debug", "notes"), "Errors", "notes"), "the filter still applies");
});

test("a record reads as its time, colour and first line", () => {
  const at = new Date(2026, 11, 3, 9, 5, 7, 42).getTime();
  assert.equal(clock(at), "09:05:07.042");
  assert.equal(firstLine("TypeError: no\n    at f"), "TypeError: no …");
  assert.equal(firstLine("one line"), "one line");
  assert.equal(levelColor("error"), "$danger");
  assert.equal(levelColor("warn"), "$warn");
  assert.equal(levelColor("debug"), "$muted");
  assert.equal(levelColor("print"), "$text");
});
