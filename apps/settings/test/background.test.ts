// The Desktop section's model: reading the background setting as the compositor
// does (crates/renderer/src/background.rs), and editing a gradient.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import {
  BACKGROUND_KEY,
  GLOBE_DAY,
  GLOBE_NIGHT,
  GLOBE_PREVIEW,
  GRAIN_KEY,
  GRADIENT_PRESETS,
  MAX_COLORS,
  addStop,
  applyPreset,
  grainOf,
  isColor,
  presetOf,
  backgroundOf,
  moveStop,
  photoOf,
  previewOf,
  previewPicture,
  recolor,
  removeStop,
  rowsOf,
  savedAs,
  switchKind,
  takesGrain,
  type GradientValue,
} from "../src/background.ts";

const doc = (value: unknown) => ({ data: { value } });
const HASH = "ab".repeat(32);

test("the key is the one the compositor follows", () => {
  assert.equal(BACKGROUND_KEY, "desktop.background");
});

test("no setting, or one the compositor can't use, is the theme", () => {
  assert.deepEqual(backgroundOf(undefined), { kind: "theme" });
  assert.deepEqual(backgroundOf(doc(true)), { kind: "theme" });
  assert.deepEqual(backgroundOf(doc({ kind: "lava" })), { kind: "theme" });
  assert.deepEqual(backgroundOf(doc({ kind: "color", color: "blue" })), { kind: "theme" });
  assert.deepEqual(backgroundOf(doc({ kind: "gradient", colors: ["#ffffff"] })), { kind: "theme" });
  assert.deepEqual(backgroundOf(doc({ kind: "photo", blob: "../etc" })), { kind: "theme" });
});

test("each kind reads with its choices, filled in as the compositor fills them", () => {
  assert.deepEqual(backgroundOf(doc({ kind: "color", color: "#336699" })), { kind: "color", color: "#336699" });
  assert.deepEqual(backgroundOf(doc({ kind: "gradient", colors: ["#000000", "#ffffff"], angle: -90 })), {
    kind: "gradient",
    colors: ["#000000", "#ffffff"],
    stops: [0, 1],
    angle: 270,
    shape: "linear",
  });
  assert.deepEqual(backgroundOf(doc({ kind: "drift", palette: "nowhere", speed: "warp" })), {
    kind: "drift",
    palette: "sunset",
    speed: "medium",
  });
  assert.deepEqual(backgroundOf(doc({ kind: "snow", density: "heavy" })), {
    kind: "snow",
    density: "heavy",
    speed: "medium",
    settle: true,
  });
  assert.deepEqual(backgroundOf(doc({ kind: "snow", settle: false })), {
    kind: "snow",
    density: "medium",
    speed: "medium",
    settle: false,
  });
  const notABoolean = backgroundOf(doc({ kind: "snow", settle: "no" }));
  assert.ok(notABoolean.kind === "snow" && notABoolean.settle, "not a boolean: on, as the compositor reads it");
  assert.deepEqual(backgroundOf(doc({ kind: "photo", blob: HASH.toUpperCase(), fit: "contain" })), {
    kind: "photo",
    blob: HASH,
    fit: "contain",
    fill: "#000000",
  });
});

test("a gradient keeps at most eight colours", () => {
  const colors = ["#000000", "#111111", "#222222", "#333333", "#444444", "#555555", "#666666", "#777777", "#888888"];
  const g = backgroundOf(doc({ kind: "gradient", colors }));
  assert.equal(g.kind === "gradient" && g.colors.length, MAX_COLORS);
});

test("switching kinds carries a colour over, and a photo waits for one to be picked", () => {
  const color = { kind: "color", color: "#ff0000" } as const;
  const g = switchKind(color, "gradient");
  assert.equal(g?.kind === "gradient" && g.colors[0], "#ff0000");
  assert.deepEqual(switchKind(g!, "color"), color);
  assert.equal(switchKind(color, "photo"), null);
  assert.deepEqual(switchKind(color, "snow"), { kind: "snow", density: "medium", speed: "medium", settle: true });
  assert.deepEqual(switchKind(color, "photo", HASH), { kind: "photo", blob: HASH, fit: "cover", fill: "#000000" });
  assert.deepEqual(switchKind(color, "theme"), { kind: "theme" });
});

test("the globe needs its maps, and keeps a place it's seen from", () => {
  const maps = { day: HASH, night: "cd".repeat(32) };
  const color = { kind: "color", color: "#ff0000" } as const;
  assert.equal(switchKind(color, "globe"), null, "no maps, no globe");
  assert.deepEqual(switchKind(color, "globe", undefined, maps), { kind: "globe", ...maps });
  assert.deepEqual(backgroundOf(doc({ kind: "globe", ...maps })), { kind: "globe", ...maps });
  assert.deepEqual(backgroundOf(doc({ kind: "globe", ...maps, day: HASH.toUpperCase() })), { kind: "globe", ...maps });
  assert.deepEqual(backgroundOf(doc({ kind: "globe", ...maps, lat: 51.5, lon: 0 })), { kind: "globe", ...maps, lat: 51.5, lon: 0 });
  assert.deepEqual(backgroundOf(doc({ kind: "globe", day: HASH })), { kind: "theme" });
  assert.equal(takesGrain({ kind: "globe", ...maps }), false, "the globe covers the grain");
});

test("the preview shows a photo or the globe as a picture, and the rest as gradients", () => {
  const still = "e".repeat(64);
  assert.deepEqual(previewPicture({ kind: "globe", day: HASH, night: HASH }, () => still), { blob: still, fit: "cover" });
  // Not asked for with another background: there may be no such file.
  const none = () => assert.fail("asked for the globe's picture");
  assert.deepEqual(previewPicture({ kind: "photo", blob: HASH, fit: "contain", fill: "#000000" }, none), { blob: HASH, fit: "contain" });
  assert.equal(previewPicture({ kind: "theme" }, none), null);
  assert.equal(previewPicture({ kind: "color", color: "#123456" }, none), null);
  // At twice the preview's size, for a sharp one on any screen.
  const jpeg = readFileSync(new URL(`../assets/${GLOBE_PREVIEW}`, import.meta.url));
  assert.deepEqual(jpegSize(jpeg), { width: 640, height: 320 });
});

test("the globe's maps come with the app, twice as wide as they're high", () => {
  for (const [name, width] of [[GLOBE_DAY, 4096], [GLOBE_NIGHT, 3600]] as const) {
    const jpeg = readFileSync(new URL(`../assets/${name}`, import.meta.url));
    assert.deepEqual(jpegSize(jpeg), { width, height: width / 2 }, name);
  }
});

/** A JPEG's size, from its frame header. */
function jpegSize(b: Buffer): { width: number; height: number } | undefined {
  // Segments: 0xff, a marker, and a length that counts itself.
  for (let i = 2; b[i] === 0xff; i += 2 + b.readUInt16BE(i + 2)) {
    const marker = b[i + 1]!;
    if (marker >= 0xc0 && marker <= 0xc2) return { height: b.readUInt16BE(i + 5), width: b.readUInt16BE(i + 7) };
  }
  return undefined;
}

test("the manifest asks for the settings used here", () => {
  const manifest = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8")) as {
    moxon: { permissions: { type?: string; access?: string[]; filter?: unknown }[] };
  };
  // What the Setting entries naming `key` let the app do with it.
  const may = (key: string) =>
    manifest.moxon.permissions
      .filter((p) => p.type === "Setting" && JSON.stringify(p.filter).includes(JSON.stringify(key)))
      .flatMap((p) => p.access);
  for (const key of [BACKGROUND_KEY, GRAIN_KEY]) assert.deepEqual(may(key), ["read", "write", "create"]);
});

test("pictures are saved as references, which keep them, and read back either way", () => {
  const night = "cd".repeat(32);
  const globe = { kind: "globe", day: HASH, night, lat: 1, lon: 2 } as const;
  const photo = { kind: "photo", blob: HASH, fit: "cover", fill: "#000000" } as const;
  assert.deepEqual(savedAs(globe), { ...globe, day: { $blob: HASH }, night: { $blob: night }, blob: null });
  assert.deepEqual(savedAs(photo), { ...photo, blob: { $blob: HASH }, day: null, night: null });
  assert.deepEqual(savedAs({ kind: "theme" }), { kind: "theme", blob: null, day: null, night: null }, "none kept");
  for (const b of [globe, photo]) assert.deepEqual(backgroundOf(doc(savedAs(b))), b);
  assert.deepEqual(backgroundOf(doc({ kind: "globe", day: { $link: HASH }, night })), { kind: "theme" });
});

const g3: GradientValue = { kind: "gradient", colors: ["#000000", "#ff0000", "#ffffff"], stops: [0, 0.5, 1], angle: 180, shape: "linear" };

test("a stop moves only between its neighbours", () => {
  assert.deepEqual(moveStop(g3, 1, 0.2).stops, [0, 0.2, 1]);
  assert.deepEqual(moveStop(g3, 1, 1.5).stops, [0, 1, 1]);
  assert.deepEqual(moveStop(g3, 0, 0.9).stops, [0.5, 0.5, 1], "up to the next one");
  assert.deepEqual(g3.stops, [0, 0.5, 1], "the old one is left as it was");
});

test("colours are added in the widest gap, up to eight, and removed down to two", () => {
  const four = addStop({ ...g3, stops: [0, 0.2, 1] });
  assert.deepEqual(four.stops, [0, 0.2, 0.6, 1]);
  assert.deepEqual(four.colors, ["#000000", "#ff0000", "#ff0000", "#ffffff"]);
  let eight = four;
  while (eight.colors.length < MAX_COLORS) eight = addStop(eight);
  assert.equal(eight.colors.length, 8);
  assert.equal(addStop(eight), eight, "no ninth");
  const two = removeStop(removeStop(four, 1), 1);
  assert.deepEqual(two.colors, ["#000000", "#ffffff"]);
  assert.equal(removeStop(two, 0), two, "a gradient keeps two");
  assert.deepEqual(recolor(g3, 2, "#00ff00").colors, ["#000000", "#ff0000", "#00ff00"]);
});

test("a preview always gives every gradient prop, so none is left from before", () => {
  for (const b of [
    { kind: "theme" } as const,
    { kind: "color", color: "#123456" } as const,
    g3,
    { kind: "drift", palette: "ocean", speed: "slow" } as const,
    { kind: "snow", density: "light", speed: "fast", settle: true } as const,
    { kind: "photo", blob: HASH, fit: "contain", fill: "#101010" } as const,
    { kind: "globe", day: HASH, night: HASH } as const,
  ]) {
    const p = previewOf(b);
    assert.equal(p.gradient.length, p.gradient_stops.length, b.kind);
    assert.ok(p.gradient.length >= 2 && Number.isFinite(p.gradient_angle), b.kind);
    assert.equal(p.gradient_shape, "linear", b.kind);
  }
  assert.deepEqual(previewOf({ kind: "color", color: "#123456" }).gradient, ["#123456", "#123456"]);
});

test("a gradient's shape reads as the compositor reads it, straight unless it names rings", () => {
  const shapeOf = (shape: unknown) => {
    const g = backgroundOf(doc({ kind: "gradient", colors: ["#000000", "#ffffff"], shape }));
    return g.kind === "gradient" && g.shape;
  };
  assert.equal(shapeOf(undefined), "linear");
  assert.equal(shapeOf("circle"), "circle");
  assert.equal(shapeOf("ellipse"), "ellipse");
  assert.equal(shapeOf("conic"), "linear");
  assert.equal(shapeOf(3), "linear");
});

test("a radial gradient previews as rings, and a new gradient starts straight", () => {
  assert.equal(previewOf({ ...g3, shape: "ellipse" }).gradient_shape, "ellipse");
  assert.equal(previewOf({ ...g3, shape: "circle" }).gradient_shape, "circle");
  const g = switchKind({ kind: "color", color: "#ff0000" }, "gradient");
  assert.equal(g?.kind === "gradient" && g.shape, "linear");
});

test("photos go in rows", () => {
  assert.deepEqual(rowsOf([1, 2, 3, 4, 5, 6, 7], 3), [[1, 2, 3], [4, 5, 6], [7]]);
  assert.deepEqual(rowsOf([], 5), []);
});

test("a photo's blobs are read from the database's blob fields", () => {
  const thumb = "cd".repeat(32);
  assert.deepEqual(photoOf({ id: "p", data: { blob: { $blob: HASH }, thumb: { $blob: thumb } } }), { id: "p", blob: HASH, thumb });
  assert.deepEqual(photoOf({ id: "p", data: { blob: { $blob: HASH } } }), { id: "p", blob: HASH, thumb: HASH });
  const copy = "c".repeat(64);
  assert.deepEqual(
    photoOf({ id: "p", data: { blob: { $blob: HASH }, display: { $blob: copy } } }),
    { id: "p", blob: copy, thumb: copy },
    "a WebP's display copy, which the compositor can draw",
  );
  assert.equal(photoOf({ id: "p", data: { blob: HASH } }), null, "a bare string isn't a blob field");
});

test("a preset sets a gradient's colours and stops, not its shape or angle", () => {
  const g: GradientValue = { kind: "gradient", colors: ["#000000", "#ffffff"], stops: [0, 1], angle: 45, shape: "circle" };
  const sunset = GRADIENT_PRESETS.find((p) => p.name === "Sunset")!;
  const next = applyPreset(g, sunset);
  assert.deepEqual(next.colors, sunset.colors);
  assert.deepEqual(next.stops, sunset.stops);
  assert.equal(next.angle, 45);
  assert.equal(next.shape, "circle");
  assert.equal(presetOf(next), sunset);
  assert.equal(presetOf(g), undefined, "a gradient of its own");
  assert.equal(presetOf(moveStop(next, 1, 0.6)), undefined, "a preset changed is its own");
});

test("every preset is a gradient the compositor takes", () => {
  for (const p of GRADIENT_PRESETS) {
    assert.ok(p.colors.length >= 2 && p.colors.length <= MAX_COLORS, p.name);
    assert.equal(p.colors.length, p.stops.length, p.name);
    assert.ok(p.colors.every(isColor), p.name);
    assert.ok(p.stops.every((s, i) => s >= 0 && s <= 1 && (i === 0 || s >= p.stops[i - 1]!)), p.name);
  }
});

test("grain is its own setting, a number from 0 to 1 as the compositor reads it", () => {
  assert.equal(GRAIN_KEY, "desktop.grain");
  assert.equal(grainOf(undefined), 0);
  assert.equal(grainOf(doc("lots")), 0);
  assert.equal(grainOf(doc(0.3)), 0.3);
  assert.equal(grainOf(doc(4)), 1);
  assert.equal(grainOf(doc(-2)), 0);
});

test("every background takes grain but a photo", () => {
  assert.equal(takesGrain({ kind: "theme" }), true);
  assert.equal(takesGrain({ kind: "color", color: "#000000" }), true);
  assert.equal(takesGrain({ kind: "snow", density: "medium", speed: "medium", settle: true }), true);
  assert.equal(takesGrain({ kind: "photo", blob: HASH, fit: "cover", fill: "#000000" }), false);
});
