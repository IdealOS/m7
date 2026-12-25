import assert from "node:assert/strict";
import { test } from "node:test";

import type { WebLitePage } from "../../../sdk/src/protocol.ts";
import { addressOf, canGoBack, canGoForward, current, currentVisit, emptyHistory, formRequest, formValues, history, MAX_HISTORY, recentPages, shortAddress, STARTS, stepScale, type HistoryAction } from "../src/weblite.ts";

const after = (...actions: HistoryAction[]) => actions.reduce(history, emptyHistory);
const visit = (url: string): HistoryAction => ({ kind: "visit", url });

test("a typed address is made whole, and secure", () => {
  assert.equal(addressOf(" example.com "), "https://example.com/");
  assert.equal(addressOf("http://Example.com/Path?q=A#top"), "https://example.com/Path?q=A#top");
  assert.equal(addressOf("example.com?q=1"), "https://example.com/?q=1");
  assert.equal(addressOf("example.com:8443/x"), "https://example.com:8443/x");
  for (const s of STARTS) assert.equal(addressOf(s.url), s.url);
});

test("words and other kinds of address aren't web addresses", () => {
  for (const t of ["", "  ", "cats", "two words.com", "mailto:a@b.example", "tel:123", "file:///etc/passwd", "ftp://a.example/", "javascript:alert(1)", "https://", "#top", "/x", "user@b.example", "localhost"]) {
    assert.equal(addressOf(t), undefined, t);
  }
});

test("back and forward go through the pages visited", () => {
  let h = after(visit("a"), visit("b"), visit("b"), visit("c"));
  assert.deepEqual(h.urls, ["a", "b", "c"], "the same page twice is one visit");
  h = history(history(h, { kind: "back" }), { kind: "back" });
  assert.equal(current(h), "a");
  assert.equal(canGoBack(h), false);
  assert.equal(history(h, { kind: "back" }), h);
  assert.equal(current(history(h, { kind: "forward" })), "b");
  assert.deepEqual(history(h, visit("d")).urls, ["a", "d"], "what was ahead goes");
  assert.equal(canGoForward(history(h, visit("d"))), false);
});

test("each visit has a name of its own, found again by going back", () => {
  let h = after(visit("a"), visit("b"), visit("c"));
  const [a, b, c] = [0, 1, 2].map((at) => currentVisit({ ...h, at }));
  assert.equal(new Set([a, b, c]).size, 3);
  h = history(history(h, { kind: "back" }), { kind: "back" });
  assert.equal(currentVisit(h), a);
  // A new visit to a page that was ahead isn't the old one.
  h = history(h, visit("b"));
  assert.ok(![a, b, c].includes(currentVisit(h)));
  assert.equal(currentVisit(history(h, { kind: "arrived", url: "b2" })), currentVisit(h), "a redirect is the same visit");
  assert.equal(currentVisit(history(h, { kind: "back" })), a);
  assert.equal(currentVisit(emptyHistory), "0");
});

test("a redirect changes where the page is, not what's round it", () => {
  const h = history(after(visit("a"), visit("b")), { kind: "arrived", url: "b2" });
  assert.deepEqual(h, { urls: ["a", "b2"], at: 1, ids: [1, 2] });
  assert.equal(history(emptyHistory, { kind: "arrived", url: "x" }), emptyHistory);
});

test("history is bounded", () => {
  const h = after(...Array.from({ length: MAX_HISTORY + 5 }, (_, i) => visit(String(i))));
  assert.equal(h.urls.length, MAX_HISTORY);
  assert.equal(current(h), String(MAX_HISTORY + 4));
});

test("the last few pages are kept, newest shown last to go", () => {
  const recent = recentPages(2);
  const shown = (url: string) => ({ visit: "1", page: { url, htmlTree: null, pictures: [] } satisfies WebLitePage, images: {} });
  recent.keep(shown("a"));
  recent.keep(shown("b"));
  recent.keep(shown("a"));
  recent.keep(shown("c"));
  assert.ok(recent.get("a"));
  assert.equal(recent.get("b"), undefined);
  assert.ok(recent.get("c"));
  // One whose tree isn't held any more is fetched again.
  recent.forget("c");
  assert.equal(recent.get("c"), undefined);
  assert.ok(recent.get("a"));
});

test("small things", () => {
  assert.equal(shortAddress("https://example.com/"), "example.com");
  assert.equal(stepScale(1, 1), 1.1);
  assert.equal(stepScale(0.8, -1), 0.8);
  assert.equal(stepScale(2, 1), 2);
});

test("a form's values go as a browser writes them: in a GET's address, or a POST's body", () => {
  const values: [string, string][] = [["q", "tide tables & charts"], ["lang", "en"], ["note", "a\nb"], ["é", "~x!"]];
  const sent = "q=tide+tables+%26+charts&lang=en&note=a%0D%0Ab&%C3%A9=%7Ex%21";
  assert.equal(formValues(values), sent);
  assert.deepEqual(formRequest("https://shop.example/search?old=1#top", "get", values), { url: `https://shop.example/search?${sent}` });
  assert.deepEqual(formRequest("https://shop.example/search?old=1", "get", []), { url: "https://shop.example/search" });
  assert.equal(addressOf(formRequest("https://shop.example/s", "get", [["q", "a b"]]).url), "https://shop.example/s?q=a+b");
  // A POST keeps the action's own query, and sends the values apart from it.
  assert.deepEqual(formRequest("https://shop.example/note?to=desk#form", "post", values), { url: "https://shop.example/note?to=desk", post: sent });
  assert.deepEqual(formRequest("https://shop.example/note", "post", []), { url: "https://shop.example/note", post: "" });
});
