// The column browser: what each column lists, and what picking in it leaves.

import assert from "node:assert/strict";
import { test } from "node:test";

import { albumOf, artistOf, genreOf, shelve } from "../src/browse.ts";
import type { Track } from "../src/library.ts";

const track = (id: string, genre?: string, artist?: string, album?: string): Track => ({
  id,
  title: `Song ${id}`,
  ...(genre ? { genre } : {}),
  ...(artist ? { artist } : {}),
  ...(album ? { album } : {}),
});
const TRACKS = [
  track("1", "Rock", "The Lanterns", "Concrete Garden"),
  track("2", "rock", "Kairo", "Signal Lost"),
  track("3", "Jazz", "Kairo", "Blue"),
  track("4", undefined, "Björk", "Debut"),
  track("5", "Jazz"),
];
const ids = (ts: Track[]) => ts.map((t) => t.id).join("");

test("a column lists each name once, sorted as names are, and all tracks with none picked", () => {
  const genres = shelve(TRACKS, genreOf, null);
  assert.deepEqual(genres.names, ["Jazz", "Rock"], "spellings that differ in case are one");
  assert.equal(genres.at, -1);
  assert.equal(ids(genres.tracks), "12345", "with those that have no genre");
  assert.deepEqual(shelve(TRACKS, artistOf, null).names, ["Björk", "Kairo", "The Lanterns"], "The doesn't count");
});

test("picking narrows the columns after it and the songs", () => {
  const genre = shelve(TRACKS, genreOf, "Rock");
  assert.equal(genre.at, 1);
  assert.equal(ids(genre.tracks), "12");
  const artist = shelve(genre.tracks, artistOf, "Kairo");
  assert.deepEqual(artist.names, ["Kairo", "The Lanterns"]);
  const album = shelve(artist.tracks, albumOf, null);
  assert.deepEqual(album.names, ["Signal Lost"]);
  assert.equal(ids(album.tracks), "2");
});

test("something picked that's no longer listed is as if nothing were", () => {
  const jazz = shelve(TRACKS, genreOf, "Jazz");
  const artist = shelve(jazz.tracks, artistOf, "The Lanterns");
  assert.equal(artist.at, -1);
  assert.equal(ids(artist.tracks), "35");
});

test("a track without an artist is under its album's", () => {
  assert.deepEqual(shelve([{ ...track("6"), albumArtist: "Various" }], artistOf, null).names, ["Various"]);
});
