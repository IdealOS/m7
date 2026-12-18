import assert from "node:assert/strict";
import { test } from "node:test";

import type { PageLogins } from "@idealos/sdk";
import { filledText, insecure, keyMenu, UNLOCK } from "../src/passwords.ts";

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
  assert.deepEqual([...(m?.logins.values() ?? [])], ["a", "b", "c"]);
});

test("a fill that found no form says so; plain http is insecure", () => {
  assert.equal(filledText(2), "");
  assert.notEqual(filledText(0), "");
  assert.ok(insecure(found({ origin: "http://example.com" })));
  assert.ok(!insecure(found({})));
});
