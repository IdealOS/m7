import assert from "node:assert/strict";
import { test } from "node:test";

import type { Doc } from "moxonkit";
import {
  byline,
  dateText,
  feedName,
  feedOf,
  feedUrl,
  fitPictures,
  fullDate,
  htmlImages,
  importedText,
  listFiles,
  itemOf,
  loadButton,
  loadProblem,
  opmlOf,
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

test("subscriptions export as OPML, escaped and in the sidebar's order", () => {
  const f = (id: string, url: string, title: string, link = "") => ({ id, url, title, link, description: "", error: "", fullArticles: false });
  const xml = opmlOf([f("b", "https://b.example/rss?x=1&y=2", "Zebra <News>", "https://b.example/"), f("a", "https://a.example/feed", "")]);
  assert.equal(
    xml,
    [
      `<?xml version="1.0" encoding="UTF-8"?>`,
      `<opml version="2.0">`,
      `  <head><title>Feeds subscriptions</title></head>`,
      `  <body>`,
      `    <outline type="rss" text="a.example/feed" title="a.example/feed" xmlUrl="https://a.example/feed"/>`,
      `    <outline type="rss" text="Zebra &lt;News&gt;" title="Zebra &lt;News&gt;" xmlUrl="https://b.example/rss?x=1&amp;y=2" htmlUrl="https://b.example/"/>`,
      `  </body>`,
      `</opml>`,
      ``,
    ].join("\n"),
  );
  assert.ok(!opmlOf([f("q", "https://q.example/", 'Say "hi"\nnow')]).includes("\nnow"));
});

test("an import says what it did", () => {
  assert.equal(importedText({ found: 3, added: 3 }), "Subscribed to 3 feeds.");
  assert.equal(importedText({ found: 1, added: 1 }), "Subscribed to 1 feed.");
  assert.equal(importedText({ found: 5, added: 2 }), "Subscribed to 2 feeds. You already followed the other 3.");
  assert.equal(importedText({ found: 4, added: 0 }), "You already follow all 4 of its feeds.");
  assert.equal(importedText({ found: 1, added: 0 }), "You already follow its feed.");
  assert.equal(importedText({ found: 1200, added: 1200 }, "de-DE"), "Subscribed to 1.200 feeds.");
});

test("the subscription lists among the user's files are their XML text documents, by title", () => {
  const files = listFiles([
    doc("TextDocument", { title: "work", format: "xml" }, "w"),
    doc("TextDocument", { title: "Notes", format: "plain" }, "n"),
    doc("TextDocument", { title: "  ", format: "xml" }, "u"),
    doc("TextDocument", { title: "Blogs", format: "xml" }, "b"),
  ]);
  assert.deepEqual(files, [
    { id: "b", title: "Blogs" },
    { id: "u", title: "Untitled" },
    { id: "w", title: "work" },
  ]);
});

test("an article's pictures are at most as wide as it is", () => {
  const picture = (style: number, more = {}) => ({ role: "Image", style, kind: { Image: { alt: "", src: { Remote: "https://tram.example/map.png" }, width: 2048, height: 1536, ...more } } });
  const text = { role: "Paragraph", style: 0, kind: { Text: "Line 7" } };
  const wide = { width: { Px: 2048 }, height: { Px: 1536 } };
  const own = { width: { Px: 300 }, max_width: { Percent: 50 } };
  const tree = {
    version: 1,
    nodes: [text, picture(1, { width: null }), picture(1), picture(0), picture(2), picture(1, { background: true }), picture(3)],
    // Sets 1 and 2 don't have their styles' numbers; set 3 has a width for each range.
    sets: [[0], [2], [1], [2, 0]],
    styles: [{ display: "Block" }, own, wide],
  };
  const before = structuredClone(tree);
  const fitted = fitPictures(tree) as typeof tree;
  const max_width = { Percent: 100 };
  assert.deepEqual(fitted.styles, [...tree.styles, { height: { Px: 1536 }, max_width }, { display: "Block", max_width }]);
  assert.deepEqual(fitted.sets, [...tree.sets, [3], [4]]);
  assert.deepEqual(fitted.nodes, [text, picture(4), picture(4), picture(5), picture(2), picture(1, { background: true }), picture(3)]);
  assert.deepEqual(tree, before, "the document's own tree isn't changed");
  for (const odd of [undefined, null, "x", {}, { nodes: [null, 3, { kind: "Element" }], sets: [], styles: [] }]) assert.deepEqual(fitPictures(odd), odd);
});
