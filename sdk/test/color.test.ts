// Colours as numbers, for the colour picker.

import assert from "node:assert/strict";
import { test } from "node:test";

import { readFileSync } from "node:fs";

import { COLOR_MODELS, channelText, channelTrack, hslToRgb, modelOf, parseHex, rgbToHsl, toHex } from "../src/color.ts";
import { cssToHex, parseCssColor } from "../src/csscolor.ts";
import { OPEN_COLOR, paletteOf, parsePalette } from "../src/palettes.ts";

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

test("a channel that goes below 0 has a track from its least", () => {
  const lab = COLOR_MODELS.find((m) => m.name === "Oklab")!;
  const track = channelTrack(lab, [70, 0, 0], 1, 3);
  assert.equal(track[1], toHex(lab.to([70, 0, 0])), "0 is the middle");
  assert.equal(track[0], toHex(lab.to([70, -0.4, 0])));
});

test("every form of CSS colour comes to what Chrome shows, as the compositor's does", () => {
  const cases = JSON.parse(readFileSync(new URL("../../fixtures/css-colors.json", import.meta.url), "utf8")) as { css: string; rgb: number[] }[];
  assert.ok(cases.length > 40);
  for (const { css, rgb } of cases) {
    const c = parseHex(cssToHex(css) ?? "");
    assert.ok(c, css);
    [c.r, c.g, c.b].forEach((v, i) => assert.ok(Math.abs(v - rgb[i]!) <= 1, `${css}: ${[c.r, c.g, c.b]}, not ${rgb}`));
  }
});

test("alpha, and what isn't a colour", () => {
  assert.equal(cssToHex("oklch(100% 0 0 / 50%)"), "#ffffff80");
  assert.equal(cssToHex("rgba(255, 0, 0, 0.5)"), "#ff000080");
  assert.equal(cssToHex("#f608"), "#ff660088");
  assert.equal(cssToHex(" Red "), "#ff0000");
  assert.equal(cssToHex("transparent"), "#00000000");
  for (const bad of [
    "", "reddish", "#ff", "#ggg", "constructor", "oklab(0.5, 0.1, 0.1)", "oklch(0.5 0.1)", "oklch(0.5 0.1 20%)", "lab(50% 1px 2)",
    "color(0.1 0.2 0.3)", "color(cmyk 0 0 0)", "color(constructor 0 0 0)", "rgb(none, 0, 0)", "rgb(255, 50%, 0)", "hsl(0, 100, 50)", "currentcolor", "var(--a)",
  ]) {
    assert.equal(parseCssColor(bad), null, bad);
  }
});

test("each model writes its colours as CSS that comes back the same", () => {
  for (const m of COLOR_MODELS) {
    for (const hex of ["#339af0", "#db2777", "#000000", "#ffffff", "#808080", "#5c940d"]) {
      const css = m.css(m.from(parseHex(hex)!));
      const back = parseHex(cssToHex(css)!)!;
      const want = parseHex(hex)!;
      for (const k of ["r", "g", "b"] as const) assert.ok(Math.abs(back[k] - want[k]) <= 1, `${hex} as ${css}`);
      assert.equal(modelOf(css), css.startsWith("#") ? -1 : COLOR_MODELS.indexOf(m), css);
    }
  }
  const oklch = COLOR_MODELS.find((m) => m.name === "OKLCH")!;
  assert.equal(oklch.css(oklch.from(parseHex("#339af0")!)), "oklch(66.89% 0.1575 248.3)");
  assert.equal(oklch.css(oklch.from(parseHex("#808080")!)), "oklch(59.99% 0 0)", "a grey has no hue");
  assert.equal(modelOf("rgba(1, 2, 3, 0.5)"), 0);
  assert.equal(modelOf("hsla(1 2% 3%)"), 1);
  assert.equal(modelOf("color(srgb 0 0 0)"), -1);
});

test("a colour past sRGB comes into HSL as it shows", () => {
  const vivid = parseCssColor("oklch(70% 0.4 150)")!;
  assert.ok(vivid.r < 0);
  const hsl = COLOR_MODELS.find((m) => m.name === "HSL")!;
  assert.equal(toHex(hsl.to(hsl.from(vivid))), toHex(vivid));
});

test("a channel's value to its step", () => {
  const [l, c, h] = COLOR_MODELS.find((m) => m.name === "OKLCH")!.channels;
  assert.deepEqual([channelText(l!, 66.94), channelText(c!, 0.15812), channelText(h!, 247.6)], ["67%", "0.158", "248°"]);
});

test("Open Color has its 130 shades, white and black", () => {
  assert.equal(OPEN_COLOR.colors.length, 132);
  assert.ok(OPEN_COLOR.colors.every((c) => parseHex(c.color)));
  assert.equal(OPEN_COLOR.colors.find((c) => c.name === "blue 5")!.color, "#339af0");
  assert.equal(new Set(OPEN_COLOR.colors.map((c) => c.name)).size, 132);
});

test("a palette from lines of colours", () => {
  assert.deepEqual(parsePalette("#339af0 Sky\n\n--brand: hsl(20 90% 55%);\noklch(70% 0.15 150)\r\nff0044\n/* more */\nred, rgb(1, 2, 3) #fff", " Mine "), {
    palette: {
      name: "Mine",
      colors: [
        { color: "#339af0", name: "Sky" },
        { color: "hsl(20 90% 55%)", name: "brand" },
        { color: "oklch(70% 0.15 150)" },
        { color: "#ff0044" },
        { color: "red" },
        { color: "rgb(1, 2, 3)" },
        { color: "#fff" },
      ],
    },
  });
  assert.deepEqual(parsePalette("#fff\nnope", "x"), { error: "Line 2 isn't a colour: nope" });
  assert.deepEqual(parsePalette("#fff"), { error: "It needs a name." });
  assert.deepEqual(parsePalette("  ", "x"), { error: "There are no colours in it." });
  assert.ok("error" in parsePalette("#fff\n".repeat(1025), "x"));
});

test("a GIMP palette", () => {
  const gpl = "GIMP Palette\nName: Dusk\nColumns: 4\n#\n255 128   0\tOrange peel\n  0   0  16  Untitled\n";
  assert.deepEqual(parsePalette(gpl), {
    palette: { name: "Dusk", colors: [{ color: "#ff8000", name: "Orange peel" }, { color: "#000010" }], columns: 4 },
  });
  assert.deepEqual(parsePalette("GIMP Palette\n1 2 x", "x"), { error: "Line 2 isn't a colour: 1 2 x" });
});

test("a palette from JSON: its own form, a list, and colours by name", () => {
  const own = { name: "Own", colors: [{ color: "#fff", name: "White" }, "#000"], columns: 2 };
  assert.deepEqual(parsePalette(JSON.stringify(own)), { palette: { name: "Own", colors: [{ color: "#fff", name: "White" }, { color: "#000" }], columns: 2 } });
  assert.deepEqual(parsePalette('["red"]', "x"), { palette: { name: "x", colors: [{ color: "red" }] } });
  // As Open Color's own file and Tailwind's have them.
  assert.deepEqual(parsePalette('{"white": "#fff", "red": ["#f00", "#e00"], "blue": {"50": "#00f", "100": "#00e"}}', "x"), {
    palette: {
      name: "x",
      colors: [
        { color: "#fff", name: "white" },
        { color: "#f00", name: "red 0" },
        { color: "#e00", name: "red 1" },
        { color: "#00f", name: "blue 50" },
        { color: "#00e", name: "blue 100" },
      ],
      columns: 2,
    },
  });
  for (const bad of ["{", '{"colors": 3}', '["nope"]', "[1]", '{"a": null}', "{}", '{"colors": []}']) assert.ok("error" in parsePalette(bad, "x"), bad);
});

test("a stored palette leaves out what isn't a colour", () => {
  assert.deepEqual(paletteOf({ name: "p", colors: [{ color: "#fff" }, { color: "?" }, 3], columns: 99 }), { name: "p", colors: [{ color: "#fff" }] });
  assert.equal(paletteOf({ name: "p", colors: [] }), null);
  assert.equal(paletteOf({ colors: [{ color: "#fff" }] }), null);
});
