import assert from "node:assert/strict";
import { test } from "node:test";
import { lolspeak } from "../src/lolspeak.ts";

test("words become lolspeak, one of a word's spellings by chance", () => {
  assert.equal(lolspeak("Hello world", () => 0), "oh hai wurrld");
  assert.equal(lolspeak("Hello world", () => 0.99), "oh hai wrld");
  assert.equal(lolspeak("I can have the kitten", () => 0), "i can has teh kitteh");
});

test("longer matches win, and what's put in isn't translated again", () => {
  assert.equal(lolspeak("really", () => 0), "rly");
  assert.equal(lolspeak("oh really", () => 0), "orly");
  // "likes" has "is"-like letters in it, and "cat" is in "ceiling cat".
  assert.equal(lolspeak("cat", () => 0), "kitteh");
});

test("lines and what isn't in the dictionary stay", () => {
  assert.equal(lolspeak("42!\nzzz"), "42!\nzzz");
  assert.equal(lolspeak(""), "");
});
