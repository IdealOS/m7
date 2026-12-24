// Remote files: paths on a server, and how a remote document's place, state
// and errors read.

import assert from "node:assert/strict";
import { test } from "node:test";

import { codeOf, itemsIn, joinPath, modifiedText, openProblem, parentOf, placeOf, SERVERS_SETTINGS, sizeText, sourceOf, stateText } from "../src/remote-text.ts";
import type { RemoteServer } from "@idealos/sdk";

test("paths go up and in", () => {
  assert.equal(parentOf("/home/josh/src"), "/home/josh");
  assert.equal(parentOf("/home/josh/src/"), "/home/josh");
  assert.equal(parentOf("/home"), "/");
  assert.equal(parentOf("/"), "/");
  assert.equal(joinPath("/home/josh", "a.rs"), "/home/josh/a.rs");
  assert.equal(joinPath("/", "etc"), "/etc");
});

test("a remote document says where its file is", () => {
  const source = { server: "s1", path: "/srv/site/index.html", hash: "ab" };
  assert.deepEqual(sourceOf({ remote: source }), source);
  assert.equal(sourceOf({ body: "x" }), undefined);
  assert.equal(sourceOf({ remote: { server: 3 } }), undefined);
  assert.equal(sourceOf(undefined), undefined);
  const servers = [{ id: "s1", name: "Web box" }] as RemoteServer[];
  assert.equal(placeOf(source, servers), "Web box: /srv/site/index.html");
  assert.equal(placeOf(source, []), "A removed server: /srv/site/index.html");
});

test("writing states read plainly, with what went wrong", () => {
  assert.equal(stateText(null), "Connecting…");
  assert.equal(stateText({ state: "saved" }), "Saved");
  assert.equal(stateText({ state: "saving" }), "Saving…");
  assert.equal(stateText({ state: "offline", error: "connection refused" }), "Can't reach the server; trying again (connection refused)");
  assert.equal(stateText({ state: "saved", error: "old news" }), "Saved", "a failure that's over isn't shown");
  assert.equal(stateText({ state: "conflict" }), "Changed on the server too");
});

test("sizes and errors", () => {
  assert.equal(sizeText(undefined), "");
  assert.equal(sizeText(900, "en-US"), "900 B");
  assert.equal(sizeText(4096, "en-US"), "4 KB");
  assert.equal(sizeText(3 * 1024 * 1024, "en-US"), "3.0 MB");
  assert.equal(sizeText(3 * 1024 * 1024, "de-DE"), "3,0 MB");
  assert.match(openProblem("auth_failed", "x"), /Manage Servers/);
  assert.match(openProblem("auth_failed", "x"), /password/);
  assert.match(openProblem("not_text", "x"), /isn't text/);
  assert.equal(openProblem("", "something odd"), "something odd");
  assert.deepEqual(codeOf({ code: "too_big", message: "big" }), { code: "too_big", message: "big" });
  assert.deepEqual(codeOf("plain"), { code: "", message: "plain" });
});

test("Manage Servers opens Settings at its Servers section", () => {
  // Settings' sectionFor maps settings:servers to its Servers section.
  assert.equal(SERVERS_SETTINGS, "settings:servers");
});

test("a folder's rows carry their full paths, which name them in the tree", () => {
  const rows = itemsIn("/home/josh", [
    { name: "site", dir: true },
    { name: "README.md", size: 2210 },
  ]);
  assert.deepEqual(
    rows.map((r) => r.path),
    ["/home/josh/site", "/home/josh/README.md"],
  );
  assert.equal(rows[0]!.entry.dir, true);
  assert.deepEqual(itemsIn("/", [{ name: "etc", dir: true }]).map((r) => r.path), ["/etc"]);
});

test("when a file changed reads as a time today and a date before", () => {
  const now = Date.UTC(2026, 11, 18, 20, 0);
  assert.equal(modifiedText(undefined, now), "");
  assert.equal(modifiedText(0, now), "");
  const today = modifiedText(now / 1000 - 60, now, "en-US");
  const earlier = modifiedText(now / 1000 - 40 * 86_400, now, "en-US");
  assert.match(today, /\d:\d\d/, "today shows the time");
  assert.notEqual(earlier, today);
  assert.match(earlier, /Nov|11/, "an older one shows its date");
});
