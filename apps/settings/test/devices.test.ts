// What's set for a keyboard or macro pad.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { KeymapDescription } from "@idealos/sdk";
import { buttonsOf, choices, deviceFrom, layersOf, listed, matching, stepsOf, stepsText, withButton, withoutLayer, type Pad } from "../src/devices.ts";

const pad: Pad = {
  Base: { global: { "183": ["undo"], "9": ["copy", "next-window"] }, "app:photos": { "183": ["photos.rotate"] } },
  Video: { global: { "184": ["switch-layer:Base"] } },
};
const action = (id: string, label: string, app?: string) => ({ action: id, label, kind: "app" as const, ...(app ? { app } : {}), keys: [], defaults: [] });
const all: KeymapDescription = {
  mod_key: "command",
  sys_key: "ctrl",
  shipped: [],
  actions: [action("undo", "Undo"), action("copy", "Copy"), action("next-window", "Next Window"), action("undo", "Undo", "photos"), action("photos.rotate", "Rotate", "photos")],
};

test("a button does what its layer and app say, or what's under them", () => {
  assert.deepEqual(stepsOf(pad, "Base", "app:photos", "183"), { steps: ["photos.rotate"], own: true });
  assert.deepEqual(stepsOf(pad, "Base", "app:photos", "9"), { steps: ["copy", "next-window"], own: false });
  assert.deepEqual(stepsOf(pad, "Video", "app:photos", "183"), { steps: ["photos.rotate"], own: false });
  assert.deepEqual(stepsOf(pad, "Base", "global", "184"), { steps: [], own: false });
  assert.deepEqual(stepsOf(undefined, "Base", "global", "1"), { steps: [], own: false });
});

test("buttons are set and cleared, and the pad itself is never changed", () => {
  const before = structuredClone(pad);
  const set = withButton(pad, "Video", "app:mail", "183", ["mail.archive"]);
  assert.deepEqual(set.Video["app:mail"], { "183": ["mail.archive"] });
  assert.deepEqual(withButton(pad, "Base", "global", "183", []).Base.global, { "9": ["copy", "next-window"] });
  assert.deepEqual(pad, before);
  assert.deepEqual(buttonsOf(pad, 20), ["9", "20", "183", "184"]);
});

test("a layer goes with what switches to it", () => {
  const more = withButton(withButton(pad, "Base", "global", "185", ["switch-layer:Video"]), "Base", "global", "186", ["copy", "switch-layer:Video"]);
  const without = withoutLayer(more, "Video");
  assert.deepEqual(layersOf(more), ["Base", "Video"]);
  assert.deepEqual(layersOf(without), ["Base"]);
  assert.equal(without.Base.global["185"], undefined);
  assert.deepEqual(without.Base.global["186"], ["copy"]);
});

test("a setting is read whatever is in it", () => {
  for (const bad of [undefined, null, 3, []]) assert.deepEqual(deviceFrom(bad, "Pad"), { name: "Pad" });
  const value = { name: "Mine", profile: "PC-style", pad: { Base: { global: { "1": "undo", "2": ["copy", 4] } }, Odd: 3 } };
  assert.deepEqual(deviceFrom(value, "Pad"), { name: "Mine", profile: "PC-style", pad: { Base: { global: { "1": ["undo"], "2": ["copy"] } }, Odd: {} } });
});

test("what a button may do is found by name", () => {
  const found = choices(all, pad, () => "Photos");
  assert.deepEqual(matching(found, "rot", 5), [{ id: "photos.rotate", label: "Rotate (Photos)" }]);
  assert.deepEqual(matching(found, "layer vid", 5).map((c) => c.id), ["switch-layer:Video"]);
  assert.equal(found.filter((c) => c.id === "undo").length, 1);
  assert.deepEqual(matching(found, " ", 5), []);
  assert.equal(stepsText(["copy", "next-window", "gone"], found), "Copy, then Next Window, then gone");
  assert.equal(stepsText([], found), "Nothing");
  assert.equal(choices(all, { Base: {} }, () => "").some((c) => c.id.startsWith("switch-layer:")), false, "with one layer");
});

test("devices are listed plugged in or not", () => {
  const list = listed([{ id: "b", name: "Keyboard" }, { id: "a", name: "USB Pad" }], [{ id: "a", value: { name: "Desk Pad" } }, { id: "c", value: { name: "Old Pad" } }]);
  assert.deepEqual(list.map((d) => [d.name, d.connected]), [["Desk Pad", true], ["Keyboard", true], ["Old Pad", false]]);
});
