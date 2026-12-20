import assert from "node:assert/strict";
import { test } from "node:test";

import type { Doc } from "@idealos/sdk";
import { added, addOptions, albumOf, albumsOf, coverOf, freshName, linksTo, moved, NEW_ALBUM, photosIn, without } from "../src/albums.ts";
import type { Photo } from "../src/photos.ts";

const doc = (id: string, data: Record<string, unknown>): Doc => ({ id, type: "Album", data, created: 0, updated: 0 }) as Doc;
const photo = (id: string): Photo => ({ id, blob: `b${id}` });

test("a document becomes an album, its links in order", () => {
  const a = albumOf(doc("a", { name: " Trip ", photos: [{ $link: "p2" }, "junk", { $link: "p1" }, { $link: "" }], cover: { $link: "p1" } }));
  assert.deepEqual(a, { id: "a", name: "Trip", photos: ["p2", "p1"], cover: "p1" });
  assert.equal(albumOf(doc("b", { name: "  " })), null, "no name, no album");
  assert.deepEqual(albumOf(doc("c", { name: "Empty" }))?.photos, []);
  assert.deepEqual(linksTo(["x", "y"]), [{ $link: "x" }, { $link: "y" }]);
});

test("albums are by name, ignoring case and accents", () => {
  const names = albumsOf([doc("1", { name: "zoo" }), doc("2", { name: "École" }), doc("3", { name: "apples" }), doc("4", {})]).map((a) => a.name);
  assert.deepEqual(names, ["apples", "École", "zoo"]);
});

test("an album shows the photos still in the library, and its cover or else its first", () => {
  const byId = new Map(["p1", "p2", "p3"].map((id) => [id, photo(id)] as const));
  const a = { id: "a", name: "A", photos: ["gone", "p3", "p1"] };
  assert.deepEqual(photosIn(a, byId).map((p) => p.id), ["p3", "p1"]);
  assert.equal(coverOf(a, byId)?.id, "p3");
  assert.equal(coverOf({ ...a, cover: "p1" }, byId)?.id, "p1");
  assert.equal(coverOf({ ...a, cover: "gone" }, byId)?.id, "p3", "a cover deleted falls back");
  assert.equal(coverOf({ ...a, photos: [] }, byId), undefined);
});

test("adding keeps each photo once, at the end; taking out keeps the rest in order", () => {
  assert.deepEqual(added(["a", "b"], ["c", "a", "c", "d"]), ["a", "b", "c", "d"]);
  assert.deepEqual(without(["a", "b", "c", "d"], ["b", "d", "x"]), ["a", "c"]);
});

test("photos move together among the ones shown, stopping at the ends", () => {
  const ids = ["a", "b", "c", "d", "e"];
  assert.deepEqual(moved(ids, ids, ["c"], -1), ["a", "c", "b", "d", "e"]);
  assert.deepEqual(moved(ids, ids, ["c"], 1), ["a", "b", "d", "c", "e"]);
  assert.deepEqual(moved(ids, ids, ["b", "c"], 1), ["a", "d", "b", "c", "e"], "a block keeps its order");
  assert.deepEqual(moved(ids, ids, ["a", "c"], 1), ["b", "a", "c", "d", "e"], "picks apart move as a block");
  assert.equal(moved(ids, ids, ["a"], -1), null, "already first");
  assert.equal(moved(ids, ids, ["e"], 1), null, "already last");
  assert.equal(moved(ids, ids, [], 1), null);
  // "x" was deleted from the library, so it isn't shown: it keeps its slot, and
  // "c" moves past "b", the one shown before it.
  assert.deepEqual(moved(["a", "b", "x", "c"], ["a", "b", "c"], ["c"], -1), ["a", "c", "x", "b"]);
});

test("a new album's name is one not taken", () => {
  assert.equal(freshName("Trip", ["Home"]), "Trip");
  assert.equal(freshName("Trip", ["trip", "Trip 2"]), "Trip 3");
  assert.deepEqual(addOptions([{ id: "a", name: "Trip", photos: [] }]), ["Trip", NEW_ALBUM]);
});
