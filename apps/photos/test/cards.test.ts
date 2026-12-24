import assert from "node:assert/strict";
import { test } from "node:test";

import type { Entry, ImportStatus, Source, UsbDrive } from "@idealos/sdk";
import { following, offerText, scanCard, stateText, type Browse, type Card } from "../src/cards.ts";

const folder = (name: string): Entry => ({ name, kind: "folder", size: 0 });
const photo = (name: string, imported = false): Entry => ({ name, kind: "image", size: 1000, ...(imported ? { imported } : {}) });
const other = (name: string): Entry => ({ name, kind: "other", size: 10 });

/** A card's folders, by path, browsed as importd would; counts the folders browsed. */
function card(folders: Record<string, Entry[]>) {
  const asked: string[] = [];
  const browse: Browse = (source: Source, path: string) => {
    assert.deepEqual(source, { drive: { serial: "1A2B-3C4D" } });
    asked.push(path);
    const entries = folders[path];
    return entries ? Promise.resolve(entries) : Promise.reject(new Error(`no folder ${path}`));
  };
  return { browse, asked };
}

const drive: UsbDrive = { serial: "1A2B-3C4D", label: "CANON", bytes: 32e9 };

test("a card's new photos are the pictures under DCIM not imported yet", async () => {
  const { browse, asked } = card({
    "": [folder("DCIM"), folder("MISC"), photo("loose.jpg")],
    DCIM: [folder("100CANON"), folder("101CANON"), other("readme.txt")],
    "DCIM/100CANON": [photo("IMG_0001.JPG", true), photo("IMG_0002.JPG"), other("IMG_0002.CR3"), { name: "MVI_0003.MOV", kind: "video", size: 9 }],
    "DCIM/101CANON": [photo("IMG_0100.JPG"), photo("IMG_0101.HEIC")],
  });
  const found = await scanCard(drive, browse);
  assert.deepEqual(found?.paths, ["DCIM/100CANON/IMG_0002.JPG", "DCIM/101CANON/IMG_0100.JPG", "DCIM/101CANON/IMG_0101.HEIC"]);
  assert.ok(!asked.includes("MISC"), "only DCIM is looked in");
  assert.equal(offerText(found!, "en-US"), "Import 3 new photos from CANON");
});

test("a drive without DCIM isn't a card, and one with nothing new offers nothing", async () => {
  assert.equal(await scanCard(drive, card({ "": [folder("Backups"), photo("x.jpg")] }).browse), null);
  const done = await scanCard(drive, card({ "": [folder("dcim")], dcim: [photo("a.jpg", true)] }).browse);
  assert.deepEqual(done?.paths, [], "a lower-case dcim is one too");
});

test("the offer and the import's progress in words", () => {
  const one: Card = { drive: { serial: "0000-0001", bytes: 1 }, paths: ["DCIM/a.jpg"] };
  const three: Card = { drive, paths: ["a", "b", "c"] };
  assert.equal(offerText(one, "en-US"), "Import 1 new photo from your camera’s card", "a card with no label");
  const running: ImportStatus = { running: true, total: 3, done: 1, imported: 1, skipped: 0, failed: 0, ignored: 0 };
  assert.equal(stateText(following(three, running)), "Importing 1 of 3 from CANON…");
  const finished = following(three, { ...running, running: false, done: 3, imported: 2, failed: 1, change_set: 42 });
  assert.deepEqual(finished, { kind: "imported", card: three, imported: 2, failed: 1, changeSet: 42 });
  assert.equal(stateText(finished), "Imported 2 photos from CANON; 1 couldn’t be read");
  assert.equal(stateText({ kind: "failed", card: three, message: "an import is already running" }), "Couldn’t import from CANON: an import is already running");
  assert.equal(stateText({ kind: "none" }), "");
  assert.equal(stateText({ kind: "imported", card: three, imported: 1234, failed: 0 }, "en-US"), "Imported 1,234 photos from CANON");
  assert.equal(stateText({ kind: "imported", card: three, imported: 1234, failed: 0 }, "de-DE"), "Imported 1.234 photos from CANON");
});
