import assert from "node:assert/strict";
import { test } from "node:test";

// Months and times are in the device's time zone; these tests pin it.
process.env.TZ = "UTC";

import type { Doc } from "@idealos/sdk";
import {
  columnsFor,
  photoCount,
  monthKey,
  monthTitle,
  newestFirst,
  photoOf,
  positionText,
  rowOf,
  rowsByMonth,
  clipItem,
  shownBlob,
  sizeText,
  stepped,
  takenText,
  turned,
  type Photo,
} from "../src/photos.ts";

const doc = (id: string, data: Record<string, unknown>): Doc => ({ id, type: "Image", data, created: 0, updated: 0 }) as Doc;
const at = (iso: string) => Date.parse(iso);
const photo = (id: string, taken?: string): Photo => ({ id, blob: `b${id}`, ...(taken ? { taken: at(taken) } : {}) });

test("a document becomes a photo, with only the fields that make sense", () => {
  const p = photoOf(
    doc("1", {
      blob: { $blob: "aa" },
      thumb: { $blob: "bb" },
      taken: 1_717_259_405_000,
      width: 4032,
      height: 3024,
      orientation: 6,
      turn: 3,
      camera: "Canon EOS R5",
      location: { lat: 48.8584, lon: 2.2945 },
      caption: "Paris",
      favorite: true,
      source: { from: "smb://x/Photos", path: "2024/IMG_1.jpg", hash: "aa" },
      type: "image/jpeg",
    }),
  );
  assert.deepEqual(p, {
    id: "1",
    blob: "aa",
    thumb: "bb",
    taken: 1_717_259_405_000,
    width: 4032,
    height: 3024,
    orientation: 6,
    turn: 3,
    camera: "Canon EOS R5",
    location: { lat: 48.8584, lon: 2.2945 },
    caption: "Paris",
    favorite: true,
    file: "2024/IMG_1.jpg",
    mime: "image/jpeg",
  });
  assert.equal(photoOf(doc("2", { caption: "no picture" })), null, "nothing to show");
  assert.equal(photoOf(doc("3", { blob: { $blob: "" } })), null);
  const bare = photoOf(doc("4", { blob: { $blob: "cc" }, taken: "yesterday", width: 10, location: { lat: 1 }, favorite: "yes" }));
  assert.deepEqual(bare, { id: "4", blob: "cc" }, "malformed fields are left out");
  assert.deepEqual(photoOf(doc("5", { blob: { $blob: "dd" }, turn: 0 })), { id: "5", blob: "dd" }, "not turned");
  assert.equal(photoOf(doc("6", { blob: { $blob: "dd" }, turn: 5 }))?.turn, 1, "a turn past a whole one");
});

test("turns go round a quarter at a time", () => {
  assert.equal(turned(0, 1), 1, "a quarter right");
  assert.equal(turned(0, -1), 3, "a quarter left is three right");
  assert.equal(turned(3, 1), 0, "all the way round");
  assert.equal(turned(2, -3), 3);
});

test("the library is newest first, with undated photos last in their own order", () => {
  const list = [photo("old", "2002-01-13T10:00:00Z"), photo("u1"), photo("new", "2024-06-01T18:30:00Z"), photo("u2"), photo("mid", "2020-11-02T00:00:00Z")];
  assert.deepEqual(newestFirst(list).map((p) => p.id), ["new", "mid", "old", "u1", "u2"]);
});

test("months have a key and a title", () => {
  assert.equal(monthKey(at("2024-06-30T23:59:00Z")), "2024-06");
  assert.equal(monthKey(undefined), "undated");
  assert.equal(monthTitle(at("2002-01-13T10:00:00Z"), "en-GB"), "January 2002");
  assert.equal(monthTitle(at("2002-01-13T10:00:00Z"), "de-DE"), "Januar 2002");
  assert.equal(monthTitle(undefined), "No date");
});

test("rows hold up to a row's worth of one month, each month starting a row", () => {
  const list = newestFirst([
    photo("a", "2024-06-03T00:00:00Z"),
    photo("b", "2024-06-02T00:00:00Z"),
    photo("c", "2024-06-01T00:00:00Z"),
    photo("d", "2024-05-20T00:00:00Z"),
    photo("e"),
  ]);
  assert.deepEqual(rowsByMonth(list, 2), [
    { heading: "June 2024", start: 0, count: 2 },
    { start: 2, count: 1 },
    { heading: "May 2024", start: 3, count: 1 },
    { heading: "No date", start: 4, count: 1 },
  ]);
  assert.deepEqual(rowsByMonth(list, 10).map((r) => r.count), [3, 1, 1]);
  assert.deepEqual(rowsByMonth([], 4), []);
  assert.equal(rowsByMonth(list, 0).length, 5, "at least one a row");
  const rows = rowsByMonth(list, 2);
  assert.deepEqual([0, 1, 2, 3, 4, 5].map((i) => rowOf(rows, i)), [0, 0, 1, 2, 3, -1]);
});

test("columns are as many tiles as fit beside the month's name", () => {
  // 16 + 140 + n × 180 + (n − 1) × 6 + 16 ≤ width
  assert.equal(columnsFor(1180, 180, 6, 140, 16), 5);
  assert.equal(columnsFor(3440, 180, 6, 140, 16), 17);
  assert.equal(columnsFor(100, 180, 6, 140, 16), 1, "always one");
});

test("stepping stays within the library", () => {
  assert.equal(stepped(3, 1, 10), 4);
  assert.equal(stepped(9, 1, 10), 9);
  assert.equal(stepped(0, -1, 10), 0);
  assert.equal(stepped(5, -10, 10), 0);
  assert.equal(stepped(5, 1, 0), 0);
});

test("the info panel's words", () => {
  assert.equal(takenText(at("2024-06-02T18:30:05Z"), "en-GB"), "Sun, 2 Jun 2024, 18:30");
  assert.equal(takenText(at("2024-06-02T18:30:05Z"), "de-DE"), "So., 2. Juni 2024, 18:30");
  assert.equal(takenText(undefined), "No date");
  assert.equal(sizeText({ id: "1", blob: "a", width: 4032, height: 3024 }), "4032 × 3024 (12.2 MP)");
  assert.equal(sizeText({ id: "1", blob: "a", width: 4032, height: 3024 }, "de-DE"), "4032 × 3024 (12,2 MP)");
  assert.equal(sizeText({ id: "1", blob: "a", width: 4032, height: 3024, orientation: 6 }), "3024 × 4032 (12.2 MP)", "upright");
  assert.equal(sizeText({ id: "1", blob: "a", width: 4032, height: 3024, turn: 1 }), "3024 × 4032 (12.2 MP)", "turned");
  assert.equal(sizeText({ id: "1", blob: "a", width: 4032, height: 3024, orientation: 6, turn: 3 }), "4032 × 3024 (12.2 MP)", "upright, then turned back");
  assert.equal(sizeText({ id: "1", blob: "a", width: 4032, height: 3024, turn: 2 }), "4032 × 3024 (12.2 MP)", "upside down");
  assert.equal(sizeText({ id: "1", blob: "a", width: 240, height: 240 }), "240 × 240");
  assert.equal(sizeText({ id: "1", blob: "a" }), "Unknown");
  assert.equal(positionText({ lat: 48.8584, lon: 2.2945 }), "48.8584° N, 2.2945° E");
  assert.equal(positionText({ lat: -33.8568, lon: -151.2153 }), "33.8568° S, 151.2153° W");
  assert.equal(positionText(undefined), "Unknown");
  assert.equal(photoCount(1), "1 photo");
  assert.equal(photoCount(12), "12 photos");
});

test("a photo goes on the clipboard as its picture, with its caption as text", () => {
  const p: Photo = { id: "1", blob: "ab".repeat(32), mime: "image/jpeg", width: 4032, height: 3024, caption: "Paris" };
  assert.deepEqual(clipItem(p), {
    text: "Paris",
    image: { blob: "ab".repeat(32), mime: "image/jpeg", width: 4032, height: 3024 },
  });
  assert.equal(clipItem({ ...p, caption: undefined })?.text, "", "no caption, no text");
  assert.equal(clipItem({ ...p, mime: "image/heic" }), null, "nothing here shows HEIC");
  assert.equal(clipItem({ ...p, mime: undefined }), null);
  assert.equal(clipItem({ ...p, width: undefined }), null, "its size is needed");
});

test("a WebP or GIF shows, and is copied as, its display copy", () => {
  const p = photoOf(
    doc("w", {
      blob: { $blob: "orig" },
      type: "image/webp",
      display: { $blob: "copy" },
      displayType: "image/png",
      width: 300,
      height: 200,
      orientation: 6,
    }),
  )!;
  assert.equal(p.display, "copy");
  assert.equal(shownBlob(p), "copy");
  assert.equal(shownBlob({ ...p, display: undefined }), "orig", "a JPEG shows itself");
  assert.deepEqual(clipItem(p)?.image, { blob: "copy", mime: "image/png", width: 200, height: 300 }, "upright");
  assert.equal(clipItem({ ...p, display: undefined, displayMime: undefined, mime: "image/heic" }), null);
});
