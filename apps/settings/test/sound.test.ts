// The Sound section's choices: outputs and levelling.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import type { OutputDevice } from "moxonkit";
import { AUTOMATIC, AUTOMATIC_ICON, chosenDevice, inputChoices, inputIcon, inputNote, levelingFrom, levelingLabel, levelingOf, LEVELINGS, outputChoices, outputIcon } from "../src/sound.ts";

const outputs: OutputDevice[] = [
  { id: "sysdefault:CARD=Headphones", name: "Headphones", kind: "headphones" },
  { id: "hdmi:CARD=vc4hdmi0,DEV=0", name: "HDMI 1", kind: "hdmi" },
  { id: "plughw:CARD=A,DEV=0", name: "USB Audio", kind: "usb" },
  { id: "plughw:CARD=B,DEV=0", name: "USB Audio", kind: "usb" },
];

test("the outputs offered: Automatic, then each there is, told apart", () => {
  assert.deepEqual(
    outputChoices(outputs, null).map((c) => [c.label, c.id]),
    [
      [AUTOMATIC, null],
      ["Headphones", "sysdefault:CARD=Headphones"],
      ["HDMI 1", "hdmi:CARD=vc4hdmi0,DEV=0"],
      ["USB Audio (plughw:CARD=A,DEV=0)", "plughw:CARD=A,DEV=0"],
      ["USB Audio (plughw:CARD=B,DEV=0)", "plughw:CARD=B,DEV=0"],
    ],
  );
});

test("a chosen output that's unplugged stays on the list", () => {
  const choices = outputChoices(outputs.slice(0, 2), "plughw:CARD=DAC,DEV=0");
  assert.deepEqual(choices.at(-1), {
    label: "plughw:CARD=DAC,DEV=0 (not connected)",
    id: "plughw:CARD=DAC,DEV=0",
    icon: "speaker",
  });
  assert.equal(outputChoices(outputs, "hdmi:CARD=vc4hdmi0,DEV=0").length, 5, "one that's there isn't listed twice");
});

test("each output's icon says what it plays through", () => {
  assert.deepEqual(
    outputChoices(outputs, null).map((c) => c.icon),
    [AUTOMATIC_ICON, "headphones", "monitor-speaker", "usb", "usb"],
  );
  assert.equal(outputIcon("bluetooth"), "headphones");
  assert.equal(outputIcon("other"), "speaker");
  assert.equal(outputIcon(undefined), "speaker", "from an audiod that doesn't say");
});

test("the microphones offered: Automatic, then each there is, and a chosen one unplugged", () => {
  const headset = { id: "hw:CARD=USB,DEV=0", name: "USB Headset", kind: "usb" as const };
  assert.deepEqual(inputChoices([headset], "hw:CARD=Gone,DEV=0"), [
    { label: AUTOMATIC, id: null, icon: AUTOMATIC_ICON },
    { label: "USB Headset", id: "hw:CARD=USB,DEV=0", icon: "usb" },
    { label: "hw:CARD=Gone,DEV=0 (not connected)", id: "hw:CARD=Gone,DEV=0", icon: "mic" },
  ]);
  assert.equal(inputIcon("bluetooth"), "headphones");
  assert.equal(inputIcon(undefined), "mic");
  assert.equal(inputNote([headset], headset.id), "Listens with USB Headset.");
  assert.match(inputNote([headset], null), /isn't connected/);
  assert.equal(inputNote([], null), "No microphone is connected.");
});

test("the output setting's value", () => {
  assert.equal(chosenDevice("hdmi:CARD=vc4hdmi0,DEV=0"), "hdmi:CARD=vc4hdmi0,DEV=0");
  assert.equal(chosenDevice(null), null);
  assert.equal(chosenDevice(""), null);
  assert.equal(chosenDevice(3), null);
});

test("levelling, read as audiod reads it", () => {
  assert.equal(levelingOf(undefined), "track", "unset: each song alike");
  assert.equal(levelingOf("album"), "album");
  assert.equal(levelingOf("loud"), "track");
  for (const [l, name] of LEVELINGS) {
    assert.equal(levelingLabel(l), name);
    assert.equal(levelingFrom(name), l);
  }
  assert.equal(levelingFrom("nonsense"), undefined);
});

test("Settings may save every sound setting it shows", () => {
  const manifest = readFileSync(new URL("../package.json", import.meta.url), "utf8");
  for (const key of ["output", "input", "leveling", "auto_switch", "alarms_at_zero"]) {
    assert.ok(manifest.includes(`"audio.${key}"`), `audio.${key} is in its permissions`);
  }
});
