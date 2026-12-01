import assert from "node:assert/strict";
import { test } from "node:test";

import type { Doc } from "@idealos/sdk";
import { bookmarkFor, bookmarkOf, comparable, MAX_TITLE, renamedTo, SEEDS, titleFor, type Bookmark } from "../src/bookmarks.ts";

function doc(data: Record<string, unknown>, id = "b1"): Doc {
  return { id, type: "Bookmark", created: 0, updated: 0, data };
}

test("a document with an address is a bookmark", () => {
  assert.deepEqual(bookmarkOf(doc({ url: "https://servo.org/", title: "Servo" })), {
    id: "b1",
    url: "https://servo.org/",
    title: "Servo",
  });
});

test("a bookmark without a title shows its address", () => {
  assert.equal(bookmarkOf(doc({ url: "https://servo.org/" }))?.title, "https://servo.org/");
  assert.equal(bookmarkOf(doc({ url: "https://servo.org/", title: "  " }))?.title, "https://servo.org/");
  assert.equal(bookmarkOf(doc({ url: "https://servo.org/", title: 7 }))?.title, "https://servo.org/");
});

test("a document without an address isn't a bookmark", () => {
  assert.equal(bookmarkOf(doc({ title: "Nowhere" })), undefined);
  assert.equal(bookmarkOf(doc({ url: "" })), undefined);
  assert.equal(bookmarkOf(doc({ url: 42 })), undefined);
});

test("addresses compare without fragments or a root's slash", () => {
  assert.equal(comparable("https://servo.org/"), comparable("https://servo.org"));
  assert.equal(comparable("https://servo.org/#news"), comparable("https://servo.org"));
  assert.equal(comparable("https://Servo.org/blog#x"), "https://servo.org/blog");
  assert.notEqual(comparable("https://servo.org/blog"), comparable("https://servo.org/blog/"));
  assert.notEqual(comparable("https://servo.org/?q=1"), comparable("https://servo.org/"));
  assert.notEqual(comparable("http://servo.org/"), comparable("https://servo.org/"));
  assert.equal(comparable("  not a url  "), "not a url");
});

test("the bookmark for a page is found by its address", () => {
  const list: Bookmark[] = [
    { id: "a", title: "Servo", url: "https://servo.org/" },
    { id: "b", title: "Blog", url: "https://servo.org/blog" },
  ];
  assert.equal(bookmarkFor(list, "https://servo.org")?.id, "a");
  assert.equal(bookmarkFor(list, "https://servo.org/blog#latest")?.id, "b");
  assert.equal(bookmarkFor(list, "https://servo.org/about"), undefined);
  assert.equal(bookmarkFor([], "https://servo.org"), undefined);
});

test("a new bookmark is named for the page, else its host, else its address", () => {
  assert.equal(titleFor("  Servo, the embeddable engine ", "https://servo.org/"), "Servo, the embeddable engine");
  assert.equal(titleFor(undefined, "https://servo.org/blog"), "servo.org");
  assert.equal(titleFor("   ", "https://servo.org/blog"), "servo.org");
  assert.equal(titleFor(undefined, "http://me@LocalHost:8080/x"), "localhost");
  assert.equal(titleFor(undefined, "https://servo.org?q=1"), "servo.org");
  assert.equal(titleFor(undefined, "file:///tmp/a.html"), "file:///tmp/a.html");
  assert.equal(titleFor(undefined, "about:blank"), "about:blank");
  assert.equal(titleFor(undefined, "nonsense"), "nonsense");
});

test("long names are clipped, counting characters", () => {
  const long = "🌐".repeat(MAX_TITLE + 20);
  const t = titleFor(long, "https://x.org/");
  assert.equal(Array.from(t).length, MAX_TITLE);
  assert.ok(t.endsWith("…"));
  assert.equal(titleFor("🌐".repeat(MAX_TITLE), "https://x.org/"), "🌐".repeat(MAX_TITLE));
});

test("a rename is the trimmed text, or nothing if it's empty", () => {
  assert.equal(renamedTo("  Docs  "), "Docs");
  assert.equal(renamedTo("   "), undefined);
  assert.equal(renamedTo(""), undefined);
});

test("the first bookmarks are distinct pages with names", () => {
  assert.ok(SEEDS.length > 0);
  const urls = SEEDS.map((s) => comparable(s.url));
  assert.equal(new Set(urls).size, urls.length);
  for (const s of SEEDS) {
    assert.ok(s.title.trim() !== "");
    assert.doesNotThrow(() => new URL(s.url));
  }
});
