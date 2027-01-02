import assert from "node:assert/strict";
import { test } from "node:test";

import type { Doc } from "moxonkit";
import {
  type Account,
  accountsOf,
  authorLine,
  BLUESKY_MAX,
  canPost,
  connectProblem,
  contextLine,
  countsLine,
  countText,
  errorWords,
  graphemeCount,
  imagesLine,
  morePosts,
  outcomeOf,
  postByline,
  postDoc,
  postNote,
  postOf,
  postProblem,
  firstWhen,
  msOf,
  postedPosts,
  scheduledDoc,
  scheduledPosts,
  scheduleNote,
  whenOf,
  whenProblem,
  tileSize,
  timelineOf,
  who,
} from "../src/social.ts";

const alice: Account = { id: "bluesky:did:plc:alice", network: "bluesky", handle: "alice.bsky.social", signedOut: false };
const gone: Account = { ...alice, id: "bluesky:did:plc:gone", handle: "gone.bsky.social", signedOut: true };

test("accounts are read from sociald's answer, oddities left out", () => {
  const answer = {
    accounts: [
      { id: alice.id, network: "bluesky", handle: alice.handle },
      { id: gone.id, network: "bluesky", handle: gone.handle, signed_out: true },
      { id: "x", network: "myspace", handle: "tom" },
      { network: "bluesky" },
      null,
    ],
  };
  assert.deepEqual(accountsOf(answer), [alice, gone]);
  assert.deepEqual(accountsOf(null), []);
  assert.deepEqual(accountsOf({ accounts: "no" }), []);
});

test("characters are counted as a reader sees them", () => {
  assert.equal(graphemeCount(""), 0);
  assert.equal(graphemeCount("hello"), 5);
  assert.equal(graphemeCount("café"), 4, "precomposed é");
  assert.equal(graphemeCount("café"), 4, "e and a combining accent");
  assert.equal(graphemeCount("👋🏽"), 1, "a skin tone joins its hand");
  assert.equal(graphemeCount("👨‍👩‍👧"), 1, "a family joined by ZWJs");
  assert.equal(graphemeCount("🇳🇿🇯🇵"), 2, "flags are pairs");
  assert.equal(graphemeCount("❤️"), 1, "a variation selector");
  assert.equal(graphemeCount("日本語"), 3);
  assert.equal(graphemeCount("́a"), 2, "a mark at the start counts");
});

test("the counter says when it's over", () => {
  assert.deepEqual(countText("hi"), { text: `2 / ${BLUESKY_MAX}`, over: false });
  assert.equal(countText("é".repeat(BLUESKY_MAX)).over, false);
  assert.equal(countText("👋🏽".repeat(BLUESKY_MAX + 1)).over, true);
});

test("what can be posted where", () => {
  assert.equal(postProblem("hi", []), "Choose an account to post to.");
  assert.equal(postProblem("hi", [alice]), "");
  assert.equal(postProblem("", [alice]), "", "nothing typed is no problem, just nothing to post");
  assert.match(postProblem("x".repeat(BLUESKY_MAX + 1), [alice]), /at most 300/);
  assert.match(postProblem("hi", [alice, gone]), /gone\.bsky\.social is signed out/);
  assert.equal(canPost("hi", [alice], false), true);
  assert.equal(canPost("hi", [alice], true), false, "not twice at once");
  assert.equal(canPost("  \n", [alice], false), false);
  assert.equal(canPost("hi", [gone], false), false);
});

test("a post is kept as it goes, then with where it went or why it didn't", () => {
  const T = Date.UTC(2026, 11, 11, 15, 0);
  const picture = { blob: "b1", w: 1200, h: 800, alt: "A window" };
  const going = postDoc(alice, "hello", T, [picture]);
  const doc = (data: Record<string, unknown>): Doc => ({ id: "p1", type: "SocialPost", created: 0, updated: 0, data });
  const read = postOf(doc(going));
  assert.deepEqual(read, { id: "p1", account: alice.id, handle: alice.handle, text: "hello", pictures: [picture], date: T, sending: true, scheduled: 0, missed: 0, url: "", error: "" });
  assert.match(postByline(read, T), /^@alice\.bsky\.social · /);
  assert.deepEqual(postNote(read, T + 1000, 60_000), { text: "Posting…", bad: false });
  assert.match(postNote(read, T + 61_000, 60_000).text, /Check on Bluesky/, "Social closed before it heard");

  const gone = postOf(doc({ ...going, ...outcomeOf({ url: "https://bsky.app/p/3k" }) }));
  assert.equal(gone.url, "https://bsky.app/p/3k");
  assert.deepEqual(postNote(gone, T + 61_000, 60_000), { text: "", bad: false });
  const bad = postOf(doc({ ...going, ...outcomeOf({ error: "Bluesky said no." }) }));
  assert.deepEqual(postNote(bad, T, 60_000), { text: "Not posted: Bluesky said no.", bad: true });

  // Ones from before there were pictures.
  assert.equal("images" in postDoc(alice, "hello", T), false);
  const old = postOf(doc({ account: alice.id, handle: alice.handle, text: "hi", date: "soon", url: "https://x.example" }));
  assert.deepEqual([old.pictures, old.date, old.sending], [[], 0, false]);
});

test("a picture can go without words", () => {
  assert.equal(canPost("", [alice], false, 1), true);
  assert.equal(canPost("", [alice], false, 0), false);
  assert.equal(canPost("", [], false, 1), false);
});

test("errors in words, by sociald's codes", () => {
  const e = (code: string, message = "") => Object.assign(new Error(message), { code });
  assert.equal(errorWords(e("refused", "Invalid identifier or password")), "Invalid identifier or password");
  assert.match(errorWords(e("signed_out")), /connect it again/);
  assert.match(errorWords(e("code_needed")), /sign-in code/);
  assert.match(errorWords(e("too_long")), /300/);
  assert.match(errorWords(e("no_such_service")), /isn’t running/);
  assert.equal(errorWords(new Error("odd")), "odd");
});

test("the Connect dialog asks for both, and a handle without spaces", () => {
  assert.match(connectProblem("", "pw"), /handle/);
  assert.match(connectProblem("alice bsky", "pw"), /no spaces/);
  assert.match(connectProblem("@alice.bsky.social", " "), /password/);
  assert.equal(connectProblem("@alice.bsky.social", "abcd-efgh"), "");
});

const page = {
  cursor: "c2",
  posts: [
    {
      uri: "at://bob/1", url: "https://bsky.app/profile/bob.example/post/1", author: { handle: "bob.example", name: "Bob" },
      text: "Read this", date: Date.UTC(2026, 11, 11, 14, 0), replies: 1, reposts: 0, likes: 2,
      link: { url: "https://x.example/a", title: "A", description: "About A" },
    },
    {
      uri: "at://cat/2", url: "u", author: { handle: "cat.example" }, text: "Snow!", date: 0, replies: 0, reposts: 3, likes: 1,
      reposted_by: { handle: "bob.example", name: "Bob" }, images: [
        { alt: "Snowy street", thumb: "https://cdn/s", width: 400, height: 300 },
        { alt: "" },
      ],
    },
    { uri: "at://dan/3", author: { handle: "dan.example" }, reply_to: { handle: "eve.example" }, quote: { text: "Deleted post" } },
    { uri: "no author" },
    7,
  ],
};

test("a timeline page is read from sociald's answer, oddities left out", () => {
  const t = timelineOf(page);
  assert.equal(t.cursor, "c2");
  assert.equal(t.posts.length, 3);
  assert.deepEqual(t.posts[0].link, { url: "https://x.example/a", title: "A", description: "About A" });
  assert.deepEqual(t.posts[1].images, [
    { alt: "Snowy street", thumb: "https://cdn/s", shape: 4 / 3, video: false },
    { alt: "", thumb: "", shape: 0, video: false },
  ]);
  assert.equal(t.posts[2].quote?.author, null);
  assert.deepEqual(timelineOf(null), { posts: [], cursor: "" });
});

test("older posts are added after, without repeats", () => {
  const [a, b, c] = timelineOf(page).posts;
  assert.deepEqual(morePosts([a!, b!], [b!, c!]).map((p) => p.uri), ["at://bob/1", "at://cat/2", "at://dan/3"]);
});

test("a picture is shown in its own shape, unless it's very long or tall", () => {
  const i = (shape: number) => ({ alt: "", thumb: "t", shape, video: false });
  assert.deepEqual(tileSize(i(4 / 3), 1), { w: 347, h: 260 });
  assert.deepEqual(tileSize(i(2), 1), { w: 360, h: 180 });
  assert.deepEqual(tileSize(i(0.75), 2), { w: 120, h: 160 });
  assert.deepEqual(tileSize(i(0), 2), { w: 213, h: 160 }, "4:3 if it isn't known");
  assert.deepEqual(tileSize(i(0.1), 2), { w: 96, h: 160 });
  assert.deepEqual(tileSize(i(20), 2), { w: 240, h: 100 });
});

test("the lines round a post", () => {
  const [a, b, c] = timelineOf(page).posts;
  const now = Date.UTC(2026, 11, 11, 15, 0);
  assert.match(authorLine(a!, now), /^Bob · @bob\.example · ./);
  assert.equal(authorLine(b!, now), "@cat.example", "no name, no date");
  assert.equal(contextLine(b!), "Reposted by Bob");
  assert.equal(contextLine(c!), "Replying to @eve.example");
  assert.equal(contextLine(a!), "");
  assert.equal(imagesLine(b!, () => true, "en-US"), "2 pictures: Snowy street");
  assert.equal(imagesLine(b!, (i) => i.thumb === "", "en-US"), "1 picture", "only those not shown");
  assert.equal(imagesLine(a!, () => true), "");
  const film = { ...a!, images: [{ alt: "Waves", thumb: "t", shape: 1, video: true }] };
  assert.equal(imagesLine(film, () => false), "Video · Open the post to watch it");
  assert.equal(imagesLine(film, () => true), "Video: Waves · Open the post to watch it");
  assert.equal(countsLine(a!, "en-US"), "1 reply · 0 reposts · 2 likes");
  assert.equal(countsLine({ ...a!, likes: 1234 }, "en-US"), "1 reply · 0 reposts · 1,234 likes");
  assert.equal(countsLine({ ...a!, likes: 1234 }, "de-DE"), "1 reply · 0 reposts · 1.234 likes");
  assert.equal(who({ handle: "x.example", name: "" }), "@x.example");
});

test("posts waiting for their time, and those missed", () => {
  const at = new Date(2027, 0, 2, 9, 0).getTime();
  const made = scheduledDoc(alice, "Later", at, []);
  assert.deepEqual([made.scheduled, made.date, "sending" in made], [at, at, false]);
  const of = (id: string, data: Record<string, unknown>) => postOf({ id, type: "SocialPost", data } as unknown as Doc);
  const all = [of("late", { scheduled: at + 9 }), of("soon", { scheduled: at }), of("missed", { missed: at - 9 }), of("posted", { url: "u" })];
  assert.deepEqual(scheduledPosts(all).map((p) => p.id), ["missed", "soon", "late"]);
  assert.deepEqual(postedPosts(all).map((p) => p.id), ["posted"]);
  assert.match(scheduleNote(all[1]!, at - 60_000, "en-US").text, /^Goes out .*9:00/);
  assert.match(scheduleNote(all[1]!, at + 600_000, "en-US").text, /Still trying/);
  const missed = scheduleNote(all[2]!, at, "en-US");
  assert.ok(missed.bad && missed.text.startsWith("Not posted: this device was off or offline"));
});

test("the time chosen for a post", () => {
  const at = new Date(2027, 0, 2, 9, 30).getTime();
  assert.deepEqual(whenOf(at), { date: "2027-01-02", time: "09:30" });
  assert.equal(msOf(whenOf(at)), at);
  assert.deepEqual(firstWhen(at), { date: "2027-01-02", time: "11:00" });
  assert.deepEqual(firstWhen(new Date(2027, 0, 2, 23, 10).getTime()), { date: "2027-01-03", time: "00:00" });
  assert.equal(whenProblem(whenOf(at), at - 1), "");
  assert.equal(whenProblem(whenOf(at), at), "That time has passed.");
  assert.equal(whenProblem({ date: "", time: "09:30" }, at), "Choose a day and a time.");
});
