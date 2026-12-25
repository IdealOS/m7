import assert from "node:assert/strict";
import { test } from "node:test";

import { computerLine, computersLine, controllers, messagesLine, messengerLine, messengers } from "../src/computers.ts";

const mac = { key: "a1", name: "Mac", control: false, controlling: false, sharing: false, seen: 0 };

test("the line says what's needed next", () => {
  assert.equal(computersLine(null), "");
  assert.match(computersLine({ on: false, messages: false, computers: [mac] }), /^Off\./);
  assert.match(computersLine({ on: true, messages: false, computers: [] }), /listed here when they connect/);
  assert.match(computersLine({ on: true, messages: false, computers: [mac] }), /Only the computers you allow/);
  assert.equal(computersLine({ on: true, messages: false, problem: "port 7381: in use", computers: [] }), "Not listening: port 7381: in use");
});

test("a computer waits, is allowed, or is in control", () => {
  assert.equal(computerLine(mac), "Wants to control this computer");
  assert.equal(computerLine({ ...mac, control: true }), "Allowed");
  assert.equal(computerLine({ ...mac, control: true, controlling: true }), "In control now");
});

test("messages have a switch and a permission of their own", () => {
  const { control: _, ...rest } = mac;
  const messenger = { ...rest, key: "b2", messages: false };
  const s = { on: false, messages: true, computers: [mac, messenger] };
  assert.deepEqual(controllers(s), [mac]);
  assert.deepEqual(messengers(s), [messenger]);
  assert.match(computersLine({ ...s, on: true, computers: [messenger] }), /listed here when they connect/);
  assert.match(messagesLine({ ...s, messages: false }), /^Off\./);
  assert.match(messagesLine({ ...s, computers: [mac] }), /for you to allow/);
  assert.match(messagesLine(s), /not answered/);
  assert.equal(messagesLine({ ...s, problem: "no vault" }), "Not listening: no vault");
  assert.equal(messengerLine(messenger), "Wants to show its messages here");
  assert.equal(messengerLine({ ...messenger, messages: true }), "Allowed, not connected now");
  assert.equal(messengerLine({ ...messenger, messages: true, sharing: true }), "Allowed, connected now");
});
