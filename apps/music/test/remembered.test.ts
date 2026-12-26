import assert from "node:assert/strict";
import { test } from "node:test";

import { browserFrom, MAX_SORTS, playerFrom, sortsFrom, widthsFrom, withSort } from "../src/remembered.ts";

test("remembered widths keep sensible numbers and leave the rest out", () => {
  assert.deepEqual(widthsFrom({ title: 210.4, artist: 5, album: 99999, rating: "wide", time: Number.NaN }), {
    title: 210,
    artist: 24,
    album: 2000,
  });
  assert.deepEqual(widthsFrom(null), {});
  assert.deepEqual(widthsFrom([1, 2]), {});
  assert.deepEqual(widthsFrom({ ["k".repeat(40)]: 100 }), {}, "a key no column has");
});

test("remembered sorts keep well-formed ones", () => {
  const stored = {
    songs: { key: "artist", dir: "desc" },
    album: { key: "time", dir: "sideways" },
    "playlist:p1": { key: 3, dir: "asc" },
    "playlist:p2": null,
  };
  assert.deepEqual(sortsFrom(stored), { songs: { key: "artist", dir: "desc" } });
  assert.deepEqual(sortsFrom("songs"), {});
});

test("the player's bar goes along the bottom unless it was put at the top", () => {
  assert.equal(playerFrom("top"), "top");
  for (const v of ["bottom", "left", undefined, null, true]) assert.equal(playerFrom(v), "bottom");
});

test("songs have no column browser until it's turned on", () => {
  assert.equal(browserFrom(true), true);
  for (const v of [false, undefined, null, "yes", 1]) assert.equal(browserFrom(v), false);
});

test("a new sort goes last, the table's own order is forgotten, and only the latest are kept", () => {
  const sorts = { songs: { key: "title", dir: "asc" as const }, album: { key: "time", dir: "desc" as const } };
  assert.deepEqual(Object.keys(withSort(sorts, "songs", { key: "artist", dir: "asc" })), ["album", "songs"]);
  assert.deepEqual(withSort(sorts, "album", { key: "order", dir: "asc" }), { songs: { key: "title", dir: "asc" } });
  assert.deepEqual(withSort(sorts, "album", undefined), { songs: { key: "title", dir: "asc" } });
  assert.deepEqual(withSort(sorts, "album", { key: "order", dir: "desc" }).album, { key: "order", dir: "desc" }, "own order backwards is a sort");

  let many = {};
  for (let i = 0; i < MAX_SORTS + 5; i++) many = withSort(many, `playlist:${i}`, { key: "title", dir: "asc" });
  const kept = Object.keys(many);
  assert.equal(kept.length, MAX_SORTS);
  assert.equal(kept[0], "playlist:5", "the oldest go");
  assert.equal(kept.at(-1), `playlist:${MAX_SORTS + 4}`);
});
