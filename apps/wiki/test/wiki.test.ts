import assert from "node:assert/strict";
import { test } from "node:test";

import {
  articlesText,
  canGoBack,
  canGoForward,
  current,
  emptyHistory,
  history,
  linkTarget,
  visitKept,
  MAX_HISTORY,
  sizeText,
  stepScale,
  type History,
} from "../src/wiki.ts";

const visit = (path: string | null, archive = "w.zim") => ({ kind: "visit" as const, visit: { archive, path } });

test("Back and Forward go through the pages visited, and a visit drops what was ahead", () => {
  let h: History = emptyHistory;
  assert.equal(canGoBack(h), false);
  h = history(h, visit(null));
  h = history(h, { kind: "arrived", path: "Main_Page" });
  h = history(h, visit("Moon"));
  h = history(h, visit("Earth"));
  assert.deepEqual(current(h), { archive: "w.zim", path: "Earth" });
  h = history(h, { kind: "back" });
  h = history(h, { kind: "back" });
  assert.deepEqual(current(h), { archive: "w.zim", path: "Main_Page" }, "the main page, where it turned out to be");
  assert.equal(canGoBack(h), false);
  h = history(h, { kind: "back" });
  assert.equal(h.at, 0, "no further back than the first");
  h = history(h, { kind: "forward" });
  assert.equal(current(h)?.path, "Moon");
  h = history(h, visit("Sun"));
  assert.equal(canGoForward(h), false, "Earth was dropped");
  assert.deepEqual(h.visits.map((v) => v.path), ["Main_Page", "Moon", "Sun"]);
});

test("visiting the page shown changes nothing, but the same page in another archive is a visit", () => {
  let h = history(emptyHistory, visit("Moon"));
  assert.equal(history(h, visit("Moon")), h);
  h = history(h, visit("Moon", "other.zim"));
  assert.equal(h.visits.length, 2);
});

test("a redirect followed changes the page shown, not the history's length", () => {
  let h = history(emptyHistory, visit("Luna"));
  h = history(h, { kind: "arrived", path: "Moon" });
  assert.deepEqual(h.visits, [{ archive: "w.zim", path: "Moon" }]);
});

test("history keeps the last pages only", () => {
  let h: History = emptyHistory;
  for (let i = 0; i < MAX_HISTORY + 10; i++) h = history(h, visit(`P${i}`));
  assert.equal(h.visits.length, MAX_HISTORY);
  assert.equal(current(h)?.path, `P${MAX_HISTORY + 9}`);
});

test("links go to the web, to another article, or nowhere", () => {
  assert.deepEqual(linkTarget("https://en.wikipedia.org/wiki/Moon"), { kind: "web", url: "https://en.wikipedia.org/wiki/Moon" });
  assert.deepEqual(linkTarget("HTTP://example.org"), { kind: "web", url: "HTTP://example.org" });
  assert.deepEqual(linkTarget("Moon"), { kind: "article", link: "Moon" });
  assert.deepEqual(linkTarget("../A/Moon#Orbit"), { kind: "article", link: "../A/Moon#Orbit" });
  assert.deepEqual(linkTarget("AC/DC"), { kind: "article", link: "AC/DC" });
  assert.deepEqual(linkTarget("Talk:Moon"), { kind: "none" }, "looks like a scheme; no archive page starts so");
  assert.deepEqual(linkTarget("mailto:a@b.c"), { kind: "none" });
  assert.deepEqual(linkTarget(""), { kind: "none" });
});

test("sizes and counts in words", () => {
  assert.equal(sizeText(512, "en-US"), "512 bytes");
  assert.equal(sizeText(1_094_936_257, "en-US"), "1.1 GB");
  assert.equal(sizeText(110_000_000_000, "en-US"), "110 GB");
  assert.equal(sizeText(1_094_936_257, "de-DE"), "1,1 GB");
  assert.equal(articlesText(1, "en-US"), "1 article");
  assert.equal(articlesText(400061, "en-US"), "400,061 articles");
  assert.equal(articlesText(400061, "de-DE"), "400.061 articles");
});

test("zoom steps through the text sizes and stops at the ends", () => {
  assert.equal(stepScale(1, 1), 1.1);
  assert.equal(stepScale(1, -1), 0.9);
  assert.equal(stepScale(2, 1), 2);
  assert.equal(stepScale(0.8, -1), 0.8);
});

test("only a page comes back from what the window kept", () => {
  assert.deepEqual(visitKept({ archive: "w", path: "Otter" }), { archive: "w", path: "Otter" });
  assert.deepEqual(visitKept({ archive: "w", path: null }), { archive: "w", path: null });
  for (const v of [undefined, null, "w", {}, { archive: "w" }, { archive: 1, path: null }, { archive: "w", path: 2 }]) assert.equal(visitKept(v), undefined);
});
