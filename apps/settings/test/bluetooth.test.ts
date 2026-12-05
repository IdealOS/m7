// The Bluetooth section's wording and lists.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { BtDevice, BtStatus } from "@idealos/sdk";

import { deviceState, errorWords, foundDevices, kindLabel, pairedDevices, summary } from "../src/bluetooth.ts";

const dev = (over: Partial<BtDevice>): BtDevice => ({
  address: "38:C4:3A:17:C7:53",
  name: "AirPods Pro",
  kind: "audio",
  paired: false,
  connected: false,
  audio: false,
  ...over,
});

const status = (devices: BtDevice[], over: Partial<BtStatus> = {}): BtStatus => ({
  present: true,
  powered: true,
  scanning: false,
  devices,
  ...over,
});

test("each device's state, in words", () => {
  assert.equal(deviceState(dev({ paired: true, connected: true, audio: true })), "Connected · a sound output");
  assert.equal(deviceState(dev({ paired: true, connected: true })), "Connected");
  assert.equal(deviceState(dev({ kind: "input", paired: true, connected: true, audio: true })), "Connected");
  assert.equal(deviceState(dev({ paired: true })), "Not connected");
  assert.equal(deviceState(dev({})), "");
});

test("paired devices and found ones go in their own lists, in btd's order", () => {
  const s = status([
    dev({ name: "AirPods Pro", paired: true }),
    dev({ address: "AC:80:0A:11:22:33", name: "WH-1000XM4" }),
    dev({ address: "5C:E9:1E:44:55:66", name: "Pixel 8", kind: "phone" }),
  ]);
  assert.deepEqual(pairedDevices(s).map((d) => d.name), ["AirPods Pro"]);
  assert.deepEqual(foundDevices(s).map((d) => d.name), ["WH-1000XM4", "Pixel 8"]);
  assert.deepEqual(pairedDevices(null), []);
  assert.deepEqual(foundDevices(null), []);
});

test("what a found device is", () => {
  assert.equal(kindLabel(dev({})), "Headphones or speaker");
  assert.equal(kindLabel(dev({ kind: "input" })), "Keyboard, mouse or controller");
  assert.equal(kindLabel(dev({ kind: "other" })), "");
});

test("a line about the adapter", () => {
  assert.equal(summary(null), "Asking the Bluetooth service…");
  assert.equal(summary(status([], { present: false })), "This device has no Bluetooth.");
  assert.equal(summary(status([], { powered: false })), "Bluetooth is off.");
  assert.equal(summary(status([], { scanning: true })), "Looking for devices…");
  assert.equal(summary(status([])), "Bluetooth is on.");
});

test("errors in plain words", () => {
  const err = (message: string, code = "failed") => Object.assign(new Error(message), { code });
  assert.equal(errorWords(err("Page Timeout"), "AirPods Pro"), "AirPods Pro didn't answer. Is it nearby, and switched on?");
  assert.equal(
    errorWords(err("Authentication Failed"), "AirPods Pro"),
    "AirPods Pro didn't accept pairing. Put it in pairing mode and try again.",
  );
  assert.equal(
    errorWords(err("F0:B3:EC:77:88:99 refused to pair"), "Magic Keyboard"),
    "Magic Keyboard didn't accept pairing. Put it in pairing mode and try again.",
  );
  assert.equal(
    errorWords(err("org.bluez.Agent wants a PIN code; btd can't ask for one yet"), "Car"),
    "Car needs a code to pair, which Settings can't ask for yet.",
  );
  assert.equal(errorWords(err("no Bluetooth device X", "not_found"), "Buds"), "Buds isn't nearby any more. Look for devices again.");
  assert.equal(errorWords(err("Bluetooth is off", "unavailable"), "Buds"), "Bluetooth is off.");
  assert.equal(errorWords(err("Something odd"), "Buds"), "Something odd");
  assert.equal(errorWords("plain", "Buds"), "plain");
});
