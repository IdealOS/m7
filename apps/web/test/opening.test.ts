import assert from "node:assert/strict";
import { test } from "node:test";

import { opening, refusal, startFrom, type PageNews, type Refusal } from "../src/opening.ts";

const failure = (code: string, message: string) => Object.assign(new Error(message), { code });
const noMemory = () => failure("limit_exceeded", "not enough memory for another page: 734 MB in use, over the 500 MB budget");
const settle = () => new Promise((r) => setImmediate(r));

test("after a restart it starts at a web page, or not at all", () => {
  assert.equal(startFrom("https://example.com/a?b#c"), "https://example.com/a?b#c");
  for (const v of [undefined, null, 7, "", "https://", "file:///etc/passwd", "javascript:alert(1)"]) assert.equal(startFrom(v), undefined);
});

/** An opening whose service answers each open with what's next in `answers`: an
 * error, or null for a page. */
function setup(answers: (Error | null)[]) {
  const asked: string[] = [];
  const went: string[] = [];
  const said: (Refusal | null)[] = [];
  const failed: string[] = [];
  let news: PageNews | undefined;
  let reloads = 0;
  let pages = 0;
  const page = {
    navigate: (url: string) => (url === "bad" ? Promise.reject(new Error("not an address")) : (went.push(url), Promise.resolve())),
    reload: () => (reloads++, Promise.resolve()),
  };
  const o = opening({
    open: (url, on) => {
      asked.push(url);
      news = on;
      const e = answers.shift();
      return e ? Promise.reject(e) : Promise.resolve(page);
    },
    onPage: () => pages++,
    onRefused: (why) => said.push(why),
    onFailed: (url) => failed.push(url),
    fallbackMs: 5000,
    timer: (() => 0) as unknown as typeof setTimeout,
  });
  return { o, asked, went, said, failed, ready: () => news?.ready(), news: () => news!, reloads: () => reloads, pages: () => pages };
}

test("a page that opens takes addresses once it's ready", async () => {
  const t = setup([null]);
  await t.o.start("https://servo.org");
  assert.equal(t.pages(), 1);
  assert.deepEqual(t.said, [null]);
  t.o.go("https://a.example/");
  assert.deepEqual(t.went, [], "held until the page says anything (#664)");
  t.ready();
  t.o.go("https://b.example/");
  assert.deepEqual(t.went, ["https://a.example/", "https://b.example/"]);
  t.o.retry();
  assert.equal(t.asked.length, 1, "nothing to try again");
});

test("a page refused for want of memory is said, and tried again on request (#519)", async () => {
  const t = setup([noMemory(), noMemory(), null]);
  await t.o.start("https://servo.org");
  assert.match(t.said.at(-1)?.title ?? "", /enough memory/);
  t.o.retry();
  await settle();
  assert.match(t.said.at(-1)?.title ?? "", /enough memory/, "still refused, still said");
  t.o.retry();
  await settle();
  assert.equal(t.said.at(-1), null, "it opened");
  assert.equal(t.pages(), 1);
  assert.deepEqual(t.asked, ["https://servo.org", "https://servo.org", "https://servo.org"]);
});

test("a page let go while hidden, with no room to load it again, is said and tried again", async () => {
  const t = setup([null]);
  await t.o.start("https://servo.org");
  t.news().loading();
  assert.equal(t.said.length, 1, "an ordinary load says nothing");
  t.news().noRoom();
  assert.match(t.said.at(-1)?.title ?? "", /enough memory/);
  t.o.retry();
  assert.deepEqual([t.reloads(), t.asked.length], [1, 1], "the same page, not another");
  t.news().noRoom();
  assert.match(t.said.at(-1)?.title ?? "", /enough memory/, "still no room");
  t.o.retry();
  t.news().loading();
  assert.equal(t.said.at(-1), null, "it's back");
  t.o.retry();
  assert.equal(t.reloads(), 2, "nothing to try again");
});

test("a page stopped for the memory it took is said, and loaded again on request", async () => {
  const t = setup([null]);
  await t.o.start("https://servo.org");
  t.news().stopped();
  assert.match(t.said.at(-1)?.title ?? "", /too much memory/);
  t.o.retry();
  t.news().loading();
  assert.deepEqual([t.reloads(), t.said.at(-1)], [1, null]);
});

test("the address asked for while there's no page is the one tried again", async () => {
  const t = setup([noMemory(), noMemory(), null]);
  await t.o.start("https://servo.org");
  t.o.go("https://news.example/story"); // Another app's link, or typed.
  await settle();
  t.o.retry();
  await settle();
  assert.deepEqual(t.asked, ["https://servo.org", "https://news.example/story", "https://news.example/story"]);
  t.ready();
  assert.deepEqual(t.went, [], "opened there: nowhere else to go");
});

test("an address asked for while a page is opening goes to that page", async () => {
  const t = setup([noMemory(), null]);
  await t.o.start("https://servo.org");
  t.o.retry();
  t.o.go("https://b.example/");
  await settle();
  assert.equal(t.asked.length, 2, "one page, not two");
  t.ready();
  assert.deepEqual(t.went, ["https://b.example/"]);
});

test("other failures aren't taken for a lack of memory", async () => {
  const first = setup([failure("no_such_service", "no service web")]);
  await assert.rejects(first.o.start("https://servo.org"), /no service web/);
  assert.deepEqual(first.said, []);

  const later = setup([noMemory(), failure("no_such_service", "no service web")]);
  await later.o.start("https://servo.org");
  later.o.retry();
  await settle();
  assert.deepEqual(later.said.at(-1), { title: "Couldn’t open the page", text: "no service web" });
  assert.equal(refusal("odd").text, "odd");
});

test("a page that can't go to an address says so", async () => {
  const t = setup([null]);
  await t.o.start("https://servo.org");
  t.ready();
  t.o.go("bad");
  await settle();
  assert.deepEqual(t.failed, ["bad"]);
});
