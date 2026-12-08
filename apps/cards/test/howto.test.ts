// How to play: every game and variant has its text, and the dialog's guide
// puts the variant's line after the game's.

import assert from "node:assert/strict";
import { test } from "node:test";

import { GAMES } from "../src/games.ts";
import { klondike } from "../src/games/klondike.ts";
import { CONTROLS, guide } from "../src/howto.ts";

test("every game says how to play it, and every variant what it changes", () => {
  for (const g of GAMES) {
    assert.ok(g.howTo.length >= 2, `${g.name} has an aim and its moves`);
    assert.ok(g.summary.trim().length > 20 && g.summary.length < 200, `${g.name} has a brief summary`);
    assert.ok(g.howTo.every((p) => p.trim().length > 20), `${g.name}'s paragraphs aren't empty`);
    for (const v of g.variants) {
      assert.ok(v.howTo.startsWith(`${v.label}:`), `${g.name}, ${v.label} starts with its label`);
    }
  }
});

test("Russian's text is its own, not Yukon's", () => {
  const [yukon, russian] = ["yukon", "russian"].map((id) => GAMES.find((g) => g.id === id));
  assert.ok(yukon && russian);
  assert.notDeepEqual(yukon.howTo, russian.howTo);
  assert.match(russian.howTo.join(" "), /its own suit/);
});

test("the guide names the variant and ends with its line", () => {
  const g = guide(klondike, "draw3");
  assert.equal(g.title, "Klondike, Draw three");
  assert.deepEqual(g.paragraphs.slice(0, -1), klondike.howTo);
  assert.match(g.paragraphs.at(-1) ?? "", /^Draw three:/);
});

test("a game without variants is just its own text", () => {
  const freecell = GAMES.find((g) => g.id === "freecell");
  assert.ok(freecell);
  assert.deepEqual(guide(freecell, ""), { title: "FreeCell", paragraphs: freecell.howTo });
});

test("the controls cover clicking, dragging and the keys", () => {
  const all = CONTROLS.join(" ");
  for (const word of ["Click", "drag", "double-click", "Space", "Escape", "Command-Z"]) assert.ok(all.includes(word), word);
});
