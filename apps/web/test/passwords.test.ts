import assert from "node:assert/strict";
import { test } from "node:test";

import type { PageLogins } from "@idealos/sdk";
import { askText, filledText, insecure, keyMenu, UNLOCK } from "../src/passwords.ts";

function found(over: Partial<PageLogins>): PageLogins {
  return { origin: "https://bsky.app", form: true, locked: false, logins: [], ...over };
}

test("no key without a site, or with nothing saved for it", () => {
  assert.equal(keyMenu(null), null);
  assert.equal(keyMenu(found({ origin: undefined })), null);
  assert.equal(keyMenu(found({})), null);
});

test("a locked vault offers to unlock, where there's a form to fill", () => {
  assert.deepEqual(keyMenu(found({ locked: true }))?.options, [UNLOCK]);
  assert.equal(keyMenu(found({ locked: true, form: false })), null);
});

test("each saved login is an item, by username and title, even with no form found yet", () => {
  const m = keyMenu(
    found({
      form: false,
      logins: [
        { id: "a", title: "Bluesky", username: "josh" },
        { id: "b", title: "Bluesky", username: "josh" },
        { id: "c", title: "Bluesky work", username: "" },
      ],
    }),
  );
  assert.deepEqual(m?.options, ["josh (Bluesky)", "josh (Bluesky) 2", "Bluesky work"]);
  assert.deepEqual([...(m?.logins.values() ?? [])].map((l) => l.id), ["a", "b", "c"]);
});

test("a fill that found no form says so; plain http is insecure", () => {
  assert.equal(filledText(2), "");
  assert.notEqual(filledText(0), "");
  assert.ok(insecure(found({ origin: "http://example.com" })));
  assert.ok(!insecure(found({})));
});

test("a login from another address of the site says where it was saved, and asks", () => {
  const google = { id: "g", title: "Google", username: "josh", site: "https://google.com" };
  const m = keyMenu(found({ origin: "https://accounts.google.com", logins: [{ id: "a", title: "Google", username: "josh" }, google] }));
  assert.deepEqual(m?.options, ["josh (Google)", "josh (Google), saved for google.com"]);
  assert.equal(
    askText({ login: google, origin: "https://accounts.google.com" }),
    "The password for josh was saved for google.com. This page is accounts.google.com, another address of the same site.",
  );
  assert.match(askText({ login: { ...google, username: "", site: "http://google.com" }, origin: "https://x.google.com" }), /^“Google” was saved for http:\/\/google\.com\./);
});
