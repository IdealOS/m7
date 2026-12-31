import assert from "node:assert/strict";
import { test } from "node:test";

import { emailOf } from "../src/mail.ts";
import { alwaysShows, linkApp, sendersFrom, withSender } from "../src/options.ts";

const from = (address: string, labels: string[] = ["INBOX"]) =>
  emailOf({ id: "e", type: "Email", created: 0, updated: 0, data: { from: { address }, date: 1, labels } });

test("senders are kept in lower case, each once, and anything else is left out", () => {
  assert.deepEqual(sendersFrom(["News@Shop.example", "news@shop.example", 3, "", " a@b.example "]), ["news@shop.example", "a@b.example"]);
  assert.deepEqual(sendersFrom("news@shop.example"), []);
  assert.deepEqual(sendersFrom(undefined), []);
  assert.deepEqual(withSender(["news@shop.example"], "Rosa@Example.com"), ["news@shop.example", "rosa@example.com"]);
  assert.deepEqual(withSender(["news@shop.example"], "NEWS@shop.example"), ["news@shop.example"]);
});

test("pictures show unasked from a chosen sender, whatever the case, but never in spam", () => {
  const senders = ["news@shop.example"];
  assert.equal(alwaysShows(from("News@Shop.example"), senders), true);
  assert.equal(alwaysShows(from("news@shop.example.evil.example"), senders), false);
  assert.equal(alwaysShows(from("rosa@example.com"), senders), false);
  assert.equal(alwaysShows(from("news@shop.example", ["SPAM"]), senders), false);
  assert.equal(alwaysShows(from(""), senders), false);
});

test("links open in Web unless Web Lite was chosen", () => {
  assert.equal(linkApp("web-lite"), "org.moxon-os.web-lite");
  for (const v of [undefined, null, "web", "org.x.other", 1]) assert.equal(linkApp(v), undefined);
});
