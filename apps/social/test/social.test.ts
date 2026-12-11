import assert from "node:assert/strict";
import { test } from "node:test";

import type { Doc } from "@idealos/sdk";
import {
  type Account,
  accountsOf,
  BLUESKY_MAX,
  canPost,
  connectProblem,
  countText,
  errorWords,
  graphemeCount,
  postByline,
  postDoc,
  postOf,
  postProblem,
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

test("a post is kept with where it went, or why it didn't", () => {
  const ok = postDoc(alice, "hello", 1000, { url: "https://bsky.app/profile/alice.bsky.social/post/3k" });
  assert.deepEqual(ok, { network: "bluesky", account: alice.id, handle: alice.handle, text: "hello", date: 1000, url: "https://bsky.app/profile/alice.bsky.social/post/3k" });
  const bad = postDoc(alice, "hello", 1000, { error: "Bluesky said no." });
  assert.equal(bad.error, "Bluesky said no.");
  assert.equal("url" in bad, false);
  const doc: Doc = { id: "p1", type: "SocialPost", created: 0, updated: 0, data: { ...bad, date: "soon" } };
  assert.deepEqual(postOf(doc), { id: "p1", account: alice.id, handle: alice.handle, text: "hello", date: 0, url: "", error: "Bluesky said no." });
  const T = Date.UTC(2026, 11, 11, 15, 0);
  assert.match(postByline(postOf({ ...doc, data: ok }), T), /^@alice\.bsky\.social · /);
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
