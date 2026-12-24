import assert from "node:assert/strict";
import { test } from "node:test";

import type { LoginSummary, SavedLogin } from "@idealos/sdk";
import {
  badge,
  draftOf,
  emptyDraft,
  hidden,
  hostOf,
  isLockedError,
  listed,
  phaseOf,
  putOf,
  restoreOf,
  siteOf,
  sitesText,
  subtitle,
  whenText,
} from "../src/logins.ts";

const summary = (id: string, title: string, origins: string[], username = "josh"): LoginSummary => ({ id, title, origins, username, modified: 0 });

test("the vault's state picks what the window shows", () => {
  assert.equal(phaseOf(null), "loading");
  assert.equal(phaseOf({ set_up: false, locked: true }), "not_set_up");
  assert.equal(phaseOf({ set_up: true, locked: true }), "locked");
  assert.equal(phaseOf({ set_up: true, locked: false }), "unlocked");
  assert.ok(isLockedError({ code: "locked" }));
  assert.ok(isLockedError({ code: "not_set_up" }));
  assert.ok(!isLockedError({ code: "not_found" }));
  assert.ok(!isLockedError(null));
});

test("sites are shown by host", () => {
  assert.equal(hostOf("https://www.bsky.app"), "bsky.app");
  assert.equal(hostOf("http://192.168.86.51:8080"), "192.168.86.51:8080");
  assert.equal(sitesText([]), "No website");
  assert.equal(sitesText(["https://bsky.app", "https://www.bsky.app"]), "bsky.app");
  assert.equal(sitesText(["https://a.com", "https://b.com", "https://c.com", "https://d.com"]), "a.com, b.com and 2 more");
  assert.equal(subtitle(summary("1", "x", ["https://bsky.app"], "")), "bsky.app");
  assert.equal(subtitle(summary("1", "x", ["https://bsky.app"])), "josh");
  assert.equal(badge({ title: "  bluesky" }), "B");
  assert.equal(badge({ title: "1password" }), "1");
  assert.equal(badge({ title: "" }), "?");
});

test("search matches every word in the title, username or sites", () => {
  const all = [summary("1", "Bluesky", ["https://bsky.app"]), summary("2", "Google", ["https://accounts.google.com"], "josh@example.com")];
  assert.deepEqual(listed(all, "").map((s) => s.id), ["1", "2"]);
  assert.deepEqual(listed(all, "bsky").map((s) => s.id), ["1"]);
  assert.deepEqual(listed(all, "GOOGLE example").map((s) => s.id), ["2"]);
  assert.deepEqual(listed(all, "google bsky"), []);
});

test("typed sites become origins", () => {
  assert.equal(siteOf("bsky.app"), "https://bsky.app");
  assert.equal(siteOf(" https://Accounts.Google.com/signin?x "), "https://accounts.google.com");
  assert.equal(siteOf("http://192.168.86.51:8080/"), "http://192.168.86.51:8080");
  assert.equal(siteOf("ftp://example.com"), null);
  assert.equal(siteOf("https://user:pw@example.com"), null);
  assert.equal(siteOf("not a site"), null);
  assert.equal(siteOf(""), null);
  assert.equal(siteOf("http://[::1]:8766/cb"), "http://[::1]:8766");
  assert.equal(siteOf("example.com:443"), "https://example.com");
  assert.equal(siteOf("example.com:99999"), null);
  assert.equal(siteOf("example.com."), "https://example.com");
});

test("a draft becomes a put, or says what's wrong", () => {
  const d = { ...emptyDraft(), title: " Bluesky ", sites: "bsky.app\nhttps://bsky.app/login\n\nwww.bsky.app", username: "josh ", password: "pw", notes: "n" };
  assert.deepEqual(putOf(d, null), {
    params: { title: "Bluesky", origins: ["https://bsky.app", "https://www.bsky.app"], username: "josh", password: "pw", notes: "n" },
  });
  const edit = putOf(d, "abc");
  assert.ok("params" in edit && edit.params.id === "abc");
  assert.deepEqual(putOf({ ...d, password: "" }, null), { problem: "A login needs a password." });
  assert.deepEqual(putOf({ ...d, sites: "not a site" }, null), { problem: "“not a site” isn't a website address." });
  assert.deepEqual(putOf({ ...emptyDraft(), password: "pw" }, null), { problem: "Give it a name, a website or a username." });
  // A password's spaces are kept.
  const spaced = putOf({ ...emptyDraft(), title: "x", password: " p w " }, null);
  assert.ok("params" in spaced && spaced.params.password === " p w ");
});

test("a login round-trips through the form, and comes back after a delete", () => {
  const l: SavedLogin = {
    id: "a",
    title: "Bluesky",
    origins: ["https://bsky.app"],
    username: "josh",
    password: "pw",
    notes: "",
    otp: "otpauth://totp/x",
    created: 1,
    modified: 2,
  };
  const d = draftOf(l);
  assert.equal(d.sites, "https://bsky.app");
  const again = putOf(d, l.id);
  assert.ok("params" in again && again.params.origins?.[0] === "https://bsky.app");
  const back = restoreOf(l);
  assert.equal(back.id, undefined, "comes back as a new login");
  assert.equal(back.otp, "otpauth://totp/x", "keeping its one-time-code setup");
});

test("passwords are hidden by bullets that don't give away much of their length", () => {
  assert.equal(hidden("ab"), "••••••••");
  assert.equal(hidden("x".repeat(40)), "•".repeat(16));
  assert.equal(hidden("0123456789ab"), "•".repeat(12));
});

test("times are said in words", () => {
  const now = new Date(2026, 10, 30, 12).getTime();
  assert.equal(whenText(null, now), "never");
  assert.equal(whenText(now - 3_600_000, now, "en-US"), "today");
  assert.equal(whenText(now - 5 * 86_400_000, now, "en-US"), "5 days ago");
  assert.equal(whenText(new Date(2026, 10, 29, 23).getTime(), now, "en-US"), "yesterday");
  assert.equal(whenText(new Date(2026, 10, 28, 23).getTime(), now, "en-US"), "2 days ago", "by the calendar, not 24 hours");
  const january = new Date(2026, 0, 15, 12).getTime();
  assert.equal(whenText(january, now, "en-US"), "Jan 15, 2026");
  assert.equal(whenText(january, now, "de-DE"), "15. Jan. 2026");
  assert.equal(whenText(now - 5 * 86_400_000, now, "de-DE"), "vor 5 Tagen");
});
