// The Display section's window shadows toggle: on unless turned off.

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  DEFAULT_TEXT_WEIGHT,
  FONT_WEIGHT_KEY,
  TEXT_WEIGHT_KEY,
  fontWeightOf,
  textWeightLabel,
  textWeightOf,
  BRIGHTNESS_KEY,
  brightnessOf,
  DIMMEST,
  GAMMA_KEY,
  gammaOf,
  GAMMAS,
  COLOR_CORRECTION_KEY,
  correctionNote,
  CANDY_CANE_KEY,
  PIE_MENU_KEY,
  GPU_OVERLAP_KEY,
  gpuOverlapOn,
  BACKGROUND_PLANE_KEY,
  backgroundPlaneOn,
  MINIMIZE_CHOICES,
  MINIMIZE_EFFECT_KEY,
  minimizeEffect,
  shadowsOn,
  DEFAULT_IDLE_SLEEP_MINUTES,
  IDLE_SLEEP_KEY,
  SLEEP_AFTER_KEY,
  SLEEP_CHOICES,
  sleepOptions,
  sleepFrom,
  sleepLabel,
  sleepMinutes,
  WINDOW_SHADOWS_KEY,
} from "../src/display.ts";

test("window shadows are on until a setting says otherwise", () => {
  assert.equal(shadowsOn(undefined), true);
});

test("a setting turns them on or off as the compositor reads it", () => {
  assert.equal(shadowsOn({ data: { value: true } }), true);
  assert.equal(shadowsOn({ data: { value: false } }), false);
  // The compositor takes anything but `true` as off, so the toggle must too.
  assert.equal(shadowsOn({ data: { value: "yes" } }), false);
  assert.equal(shadowsOn({ data: {} }), false);
});

test("the key is the one the compositor follows", () => {
  assert.equal(WINDOW_SHADOWS_KEY, "display.window_shadows");
});

test("windows minimize with Scale unless the setting says Genie, as the compositor reads it", () => {
  assert.equal(MINIMIZE_EFFECT_KEY, "appearance.minimize_effect");
  assert.equal(minimizeEffect(undefined), "scale");
  assert.equal(minimizeEffect("genie"), "genie");
  assert.equal(minimizeEffect("Genie"), "scale");
  assert.deepEqual(
    MINIMIZE_CHOICES.map(([v]) => v),
    ["scale", "genie"],
  );
});

test("the GPU overlap key is the one the compositor follows", () => {
  assert.equal(GPU_OVERLAP_KEY, "display.gpu_overlap");
});

test("the GPU overlap is on until a setting turns it off", () => {
  assert.equal(gpuOverlapOn(undefined), true);
  assert.equal(gpuOverlapOn({ data: { value: true } }), true);
  assert.equal(gpuOverlapOn({ data: { value: false } }), false);
  // The compositor takes anything but `true` as off, so the toggle must too.
  assert.equal(gpuOverlapOn({ data: { value: "yes" } }), false);
});

test("the background plane key is the one the compositor follows", () => {
  assert.equal(BACKGROUND_PLANE_KEY, "display.background_plane");
});

test("the background plane is on until a setting turns it off", () => {
  assert.equal(backgroundPlaneOn(undefined), true);
  assert.equal(backgroundPlaneOn({ data: { value: true } }), true);
  assert.equal(backgroundPlaneOn({ data: { value: false } }), false);
  // The compositor takes anything but `true` as off, so the toggle must too.
  assert.equal(backgroundPlaneOn({ data: { value: "yes" } }), false);
});

test("the candy-cane title bar key is the one the compositor follows", () => {
  assert.equal(CANDY_CANE_KEY, "appearance.candy_cane_title_bars");
  assert.equal(PIE_MENU_KEY, "desktop.pie_menu");
});

test("the display sleeps after ten minutes until a setting says otherwise", () => {
  assert.equal(SLEEP_AFTER_KEY, "display.sleep_after_minutes");
  assert.equal(sleepMinutes(undefined), 10);
  assert.equal(sleepMinutes(5), 5);
  assert.equal(sleepMinutes(0), 0, "never");
  for (const v of ["5", -1, 2.5, null, true]) assert.equal(sleepMinutes(v), 10, String(v));
});

test("a laptop on battery sleeps after fifteen minutes until a setting says otherwise", () => {
  assert.equal(IDLE_SLEEP_KEY, "power.sleep_after_minutes");
  assert.equal(sleepMinutes(undefined, DEFAULT_IDLE_SLEEP_MINUTES), 15);
  assert.equal(sleepMinutes(0, DEFAULT_IDLE_SLEEP_MINUTES), 0, "never");
});

test("a time set some other way is offered too", () => {
  assert.deepEqual(sleepOptions(15), SLEEP_CHOICES.map(([, l]) => l));
  assert.equal(sleepOptions(45)[0], "45 minutes");
  assert.equal(sleepOptions(45).length, SLEEP_CHOICES.length + 1);
});

test("each time offered reads as a label and back", () => {
  for (const [m, label] of SLEEP_CHOICES) {
    assert.equal(sleepLabel(m), label);
    assert.equal(sleepFrom(label), m);
  }
  assert.equal(sleepLabel(0), "Never");
  assert.equal(sleepLabel(45), "45 minutes", "a time set some other way");
  assert.equal(sleepFrom("45 minutes"), undefined);
});

test("Settings may write the Display section's keys (its manifest grants them)", async () => {
  const { readFile } = await import("node:fs/promises");
  const manifest = JSON.parse(await readFile(new URL("../package.json", import.meta.url), "utf8"));
  const grant = JSON.stringify(manifest);
  for (const key of [WINDOW_SHADOWS_KEY, CANDY_CANE_KEY, PIE_MENU_KEY, SLEEP_AFTER_KEY, IDLE_SLEEP_KEY, COLOR_CORRECTION_KEY, TEXT_WEIGHT_KEY, FONT_WEIGHT_KEY, BRIGHTNESS_KEY, GAMMA_KEY]) {
    assert.ok(grant.includes(JSON.stringify(key)), `${key} isn't in package.json's Setting permission`);
  }
});

test("a monitor's note says whether there's anything to correct", () => {
  assert.match(correctionNote("LG HDR WQHD", true), /LG HDR WQHD/);
  assert.match(correctionNote("Dell", false), /nothing to correct/);
});

test("the text weight is from 0 to 2, and the default only without a sensible setting", () => {
  assert.equal(textWeightOf(undefined), DEFAULT_TEXT_WEIGHT);
  assert.equal(textWeightOf("heavy"), DEFAULT_TEXT_WEIGHT);
  assert.equal(textWeightOf(0), 0, "Normal, chosen");
  assert.equal(textWeightLabel(DEFAULT_TEXT_WEIGHT), "60%");
  assert.equal(textWeightOf(0.4), 0.4);
  assert.equal(textWeightOf(3), 2);
  assert.equal(textWeightOf(-1), 0);
});

test("a font weight is a whole step in the range, and 400 without one", () => {
  assert.equal(fontWeightOf(undefined), 400);
  assert.equal(fontWeightOf("bold"), 400);
  assert.equal(fontWeightOf(525), 525);
  assert.equal(fontWeightOf(511.9), 500);
  assert.equal(fontWeightOf(0), 300);
  assert.equal(fontWeightOf(9000), 700);
});

test("the brightness shows the setting, or where the backlight is, and never off", () => {
  assert.equal(brightnessOf(40, 71), 40);
  assert.equal(brightnessOf(undefined, 71), 71);
  assert.equal(brightnessOf("bright", 71), 71);
  assert.equal(brightnessOf(0, 71), DIMMEST);
  assert.equal(brightnessOf(undefined, undefined), 100);
});

test("the gamma is neutral without a sensible setting", () => {
  assert.equal(gammaOf(undefined), 1);
  assert.equal(gammaOf("1.2"), 1);
  assert.equal(gammaOf(1.2), 1.2);
  assert.equal(gammaOf(9), GAMMAS.max);
});
