import assert from "node:assert/strict";
import { test } from "node:test";

import type { Doc } from "@idealos/sdk";
import {
  byline,
  dateText,
  feedName,
  feedOf,
  feedUrl,
  fullDate,
  htmlImages,
  itemOf,
  loadButton,
  loadProblem,
  shownItems,
  sortedFeeds,
  subscribed,
  tooBigImages,
  unreadCounts,
  webLink,
  words,
} from "../src/feeds.ts";

const doc = (type: string, data: Record<string, unknown>, id = "d1"): Doc => ({ id, type, created: 0, updated: 0, data });
const T = Date.UTC(2026, 11, 7, 10, 0);

test("feeds and items are read from their documents, oddities and all", () => {
  const f = feedOf(doc("Feed", { url: "https://tram.example/feed.xml", title: 7 }, "f1"));
  assert.deepEqual(f, { id: "f1", url: "https://tram.example/feed.xml", title: "", link: "", description: "", error: "", fullArticles: false });
  assert.equal(feedName(f), "tram.example/feed.xml");
  assert.equal(feedName({ ...f, title: "Tram Notes" }), "Tram Notes");
  const i = itemOf(doc("FeedItem", { feed: { $link: "f1" }, key: "k", title: "Line 7", date: T, read: "yes" }, "i1"));
  assert.equal(i.feed, "f1");
  assert.equal(i.date, T);
  assert.equal(i.read, false);
  assert.equal(i.starred, false);
  assert.equal(i.fullArticle, false);
  const full = itemOf(doc("FeedItem", { fullArticle: true, articleError: "Couldn’t find it." }));
  assert.deepEqual([full.fullArticle, full.articleError], [true, "Couldn’t find it."]);
  assert.equal(itemOf(doc("FeedItem", { feed: "f1" })).feed, "");
});

test("the sidebar's counts and choices pick the right items, newest first", () => {
  const items = [
    itemOf(doc("FeedItem", { feed: { $link: "a" }, title: "Old tram news", date: 1, read: true, starred: true }, "1")),
    itemOf(doc("FeedItem", { feed: { $link: "a" }, title: "New tram news", date: 3 }, "2")),
    itemOf(doc("FeedItem", { feed: { $link: "b" }, title: "Bread", summary: "A sourdough tram", date: 2 }, "3")),
  ];
  assert.deepEqual([...unreadCounts(items)], [["a", 1], ["b", 1]]);
  const ids = (xs: { id: string }[]) => xs.map((x) => x.id);
  assert.deepEqual(ids(shownItems(items, { kind: "all" }, [])), ["2", "3", "1"]);
  assert.deepEqual(ids(shownItems(items, { kind: "unread" }, [])), ["2", "3"]);
  assert.deepEqual(ids(shownItems(items, { kind: "feed", id: "a" }, [])), ["2", "1"]);
  assert.deepEqual(ids(shownItems(items, { kind: "starred" }, [])), ["1"]);
  assert.deepEqual(ids(shownItems(items, { kind: "all" }, words("  TRAM news "))), ["2", "1"]);
  assert.deepEqual(ids(shownItems(items, { kind: "all" }, words("sourdough"))), ["3"]);
  const feeds = [feedOf(doc("Feed", { url: "https://z.example/", title: "zebra" }, "z")), feedOf(doc("Feed", { url: "https://a.example/", title: "Apple" }, "a"))];
  assert.deepEqual(ids(sortedFeeds(feeds)), ["a", "z"]);
});

test("a typed address becomes a feed's address, or says what's wrong", () => {
  assert.deepEqual(feedUrl(" tram.example/feed.xml "), { url: "https://tram.example/feed.xml" });
  assert.deepEqual(feedUrl("http://tram.example/rss"), { url: "http://tram.example/rss" });
  assert.deepEqual(feedUrl("feed://tram.example/rss"), { url: "https://tram.example/rss" });
  assert.deepEqual(feedUrl("https://tram.example:8443/rss"), { url: "https://tram.example:8443/rss" });
  for (const bad of ["", "ftp://tram.example/", "javascript:alert(1)", "tram", "https://", "tram example.com", "https://exa mple.com/"]) {
    assert.ok("problem" in feedUrl(bad), bad);
  }
  const feeds = [feedOf(doc("Feed", { url: "https://Tram.example/feed/" }, "f1"))];
  assert.equal(subscribed(feeds, "http://tram.example/feed")?.id, "f1");
  assert.equal(subscribed(feeds, "https://tram.example/other"), undefined);
});

test("dates and bylines read briefly", () => {
  const now = new Date(2026, 11, 7, 18, 0).getTime();
  assert.equal(dateText(new Date(2026, 11, 7, 9, 5).getTime(), now, "en-GB"), "9:05");
  assert.equal(dateText(new Date(2026, 10, 30, 9, 5).getTime(), now, "en-GB"), "30 Nov");
  assert.equal(dateText(new Date(2025, 0, 2).getTime(), now, "en-GB"), "2 Jan 2025");
  assert.equal(dateText(new Date(2025, 0, 2).getTime(), now, "en-US"), "Jan 2, 2025");
  assert.equal(dateText(0, now), "");
  assert.equal(fullDate(new Date(2026, 11, 7, 10, 0).getTime(), "en-GB"), "Mon, 7 Dec 2026, 10:00");
  const item = itemOf(doc("FeedItem", { feed: { $link: "f1" }, author: "Ana Ruiz", date: new Date(2026, 11, 7, 10, 0).getTime() }));
  const feed = feedOf(doc("Feed", { url: "https://tram.example/", title: "Tram Notes" }, "f1"));
  assert.equal(byline(item, feed), `Tram Notes  ·  Ana Ruiz  ·  ${fullDate(new Date(2026, 11, 7, 10, 0).getTime())}`);
  assert.equal(byline({ ...item, author: "", date: 0 }, undefined), "");
});

test("only web links are shown to copy; load errors read as words", () => {
  assert.equal(webLink("https://tram.example/a"), "https://tram.example/a");
  assert.equal(webLink("mailto:a@b.example"), null);
  assert.equal(loadProblem([undefined, new Error("too big")]), "Couldn’t load the feeds: too big");
  assert.equal(loadProblem([undefined]), "");
});

test("an item's pictures from the web are cached blobs' hashes by URL", () => {
  const hash = "ab".repeat(32);
  const v = { "https://imgs.example/1.png": hash, "https://imgs.example/old.png": { $blob: hash }, bad: "nope", link: { $link: "d1" }, none: null };
  assert.deepEqual(htmlImages(v), { "https://imgs.example/1.png": hash, "https://imgs.example/old.png": hash });
  assert.deepEqual(htmlImages(undefined), {});
  assert.deepEqual(htmlImages([1]), {});
});

test("pictures too big to fetch unasked offer a button that says how big", () => {
  assert.deepEqual(tooBigImages({ "https://nasa.example/a.jpg": 20 * 1024 * 1024, "https://nasa.example/b.jpg": 0, bad: "x", neg: -1 }), {
    "https://nasa.example/a.jpg": 20 * 1024 * 1024,
    "https://nasa.example/b.jpg": 0,
  });
  assert.deepEqual(tooBigImages(null), {});
  assert.equal(loadButton(20 * 1024 * 1024), "Load picture (20 MB)");
  assert.equal(loadButton(6.5 * 1024 * 1024), "Load picture (6.5 MB)");
  assert.equal(loadButton(0), "Load picture");
  assert.equal(loadButton(0, "failed"), "Couldn’t load it. Try again");
  // Loading: a bar when the size is known, from the server or feedd.
  assert.deepEqual(loadButton(0, { done: 4, total: 10 }), { label: "Loading… 40%", progress: 0.4 });
  assert.deepEqual(loadButton(10, { done: 5 }), { label: "Loading… 50%", progress: 0.5 });
  assert.equal(loadButton(0, { done: 3.2 * 1024 * 1024 }), "Loading… 3.2 MB");
  assert.equal(loadButton(0, { done: 0 }), "Loading…");
});
