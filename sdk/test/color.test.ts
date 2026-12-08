// Colours as numbers, for the colour picker.

import assert from "node:assert/strict";
import { test } from "node:test";

import { COLOR_MODELS, channelTrack, hslToRgb, parseHex, rgbToHsl, toHex } from "../src/color.ts";

test("hex text to RGB and back", () => {
  assert.deepEqual(parseHex("#2563eb"), { r: 0x25, g: 0x63, b: 0xeb });
  assert.deepEqual(parseHex("#2563EBff"), { r: 0x25, g: 0x63, b: 0xeb }, "alpha left out");
  assert.equal(parseHex("2563eb"), null);
  assert.equal(parseHex("#fff"), null);
  assert.equal(toHex({ r: 37, g: 99, b: 235 }), "#2563eb");
  assert.equal(toHex({ r: 300, g: -4, b: 127.6 }), "#ff0080", "kept within range, rounded");
});

test("HSL to RGB and back", () => {
  assert.deepEqual(rgbToHsl({ r: 255, g: 0, b: 0 }), { h: 0, s: 100, l: 50 });
  assert.equal(toHex(hslToRgb({ h: 120, s: 100, l: 25 })), "#008000");
  assert.equal(toHex(hslToRgb({ h: 0, s: 0, l: 100 })), "#ffffff");
  for (const hex of ["#2563eb", "#14b8a6", "#f97316", "#7c3aed", "#e2e8f0", "#000000"]) {
    assert.equal(toHex(hslToRgb(rgbToHsl(parseHex(hex)!))), hex, hex);
  }
});

test("each model goes to RGB and back", () => {
  const c = parseHex("#db2777")!;
  for (const m of COLOR_MODELS) {
    assert.equal(m.from(c).length, m.channels.length, m.name);
    assert.equal(toHex(m.to(m.from(c))), "#db2777", m.name);
  }
});

test("a channel's track runs from none of it to all of it", () => {
  const rgb = COLOR_MODELS.find((m) => m.name === "RGB")!;
  assert.deepEqual(channelTrack(rgb, [0, 128, 255], 0, 2), ["#0080ff", "#ff80ff"]);
  const hsl = COLOR_MODELS.find((m) => m.name === "HSL")!;
  const hue = channelTrack(hsl, [0, 100, 50], 0);
  assert.equal(hue.length, 7);
  assert.equal(hue[0], "#ff0000");
  assert.equal(hue[6], "#ff0000", "all the way round");
});
