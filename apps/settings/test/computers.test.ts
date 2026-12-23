import assert from "node:assert/strict";
import { test } from "node:test";

import { computerLine, computersLine } from "../src/computers.ts";

const mac = { key: "a1", name: "Mac", allowed: false, controlling: false, seen: 0 };

test("the line says what's needed next", () => {
  assert.equal(computersLine(null), "");
  assert.match(computersLine({ on: false, computers: [mac] }), /^Off\./);
  assert.match(computersLine({ on: true, computers: [] }), /listed here when they connect/);
  assert.match(computersLine({ on: true, computers: [mac] }), /Only the computers you allow/);
  assert.equal(computersLine({ on: true, problem: "port 7381: in use", computers: [] }), "Not listening: port 7381: in use");
});

test("a computer waits, is allowed, or is in control", () => {
  assert.equal(computerLine(mac), "Wants to control this computer");
  assert.equal(computerLine({ ...mac, allowed: true }), "Allowed");
  assert.equal(computerLine({ ...mac, allowed: true, controlling: true }), "In control now");
});
