import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { type Export, ExportError, maybeExport, parseCsv, readExport, toChromeCsv } from "../src/exports.ts";

const fixture = (name: string): Export => readExport(readFileSync(new URL(`../../../fixtures/passwords/${name}`, import.meta.url), "utf8"));

test("CSV fields may hold commas, quotes and line breaks", () => {
  assert.deepEqual(parseCsv('\uFEFFa,b\r\n"1,\n2","say ""hi"""\r\n\r\n,\nlast,"x"'), [["a", "b"], ["1,\n2", 'say "hi"'], ["", ""], ["last", "x"]]);
  assert.deepEqual(parseCsv('p\nab"c\n'), [["p"], ['ab"c']], "a quote inside a bare field is itself");
  assert.throws(() => parseCsv('a,b\n"cut off'), ExportError);
});

test("Apple Passwords", () => {
  const e = fixture("apple.csv");
  assert.equal(e.from, "Apple Passwords");
  assert.equal(e.noPassword, 1, "a passkey alone");
  assert.deepEqual(e.logins[0], {
    title: "accounts.google.com",
    origins: ["https://accounts.google.com"],
    username: "rosa@example.com",
    password: 'Kx7#,"quoted"',
    notes: "Recovery codes are\nin the safe.",
    otp: "otpauth://totp/Google:rosa?secret=JBSWY3DPEHPK3PXP",
    modified: null,
  });
  // A row for each website is one login.
  assert.deepEqual(e.logins[1]!.origins, ["https://en.wikipedia.org", "https://www.wikipedia.org"]);
  assert.equal(e.logins.length, 4);
});

test("Chrome", () => {
  const e = fixture("chrome.csv");
  assert.equal(e.from, "Chrome");
  assert.deepEqual(e.logins.map((l) => [l.title, l.origins, l.username, l.password]), [
    ["bsky.app", ["https://bsky.app"], "rosa.example.com", "tidal-ferns-40-quiet"],
    ["Library", [], "29900", "4417"],
    ["192.168.1.20", ["http://192.168.1.20:8096"], "rosa", "popcorn-sunday"],
  ]);
  assert.equal(e.logins[0]!.notes, "main account");
});

test("Firefox, with when each password was changed", () => {
  const e = fixture("firefox.csv");
  assert.equal(e.from, "Firefox");
  assert.equal(e.notLogins, 1, "Firefox's own account");
  assert.deepEqual(e.logins.map((l) => [l.origins, l.username, l.modified]), [[["https://github.com"], "rosamendes", 1790000000000]]);
});

test("Bitwarden, both ways", () => {
  const csv = fixture("bitwarden.csv");
  const json = fixture("bitwarden.json");
  for (const e of [csv, json]) {
    assert.equal(e.from, "Bitwarden");
    assert.equal(e.notLogins, 1, "a note");
    assert.deepEqual(e.logins.map((l) => [l.title, l.origins, l.username, l.password, l.otp]), [
      ["GitHub", ["https://github.com", "https://gist.github.com"], "rosamendes", "orbit-lantern", "otpauth://totp/GitHub?secret=JBSWY3DPEHPK3PXP"],
    ]);
  }
  assert.equal(csv.logins[0]!.modified, null);
  assert.equal(json.logins[0]!.modified, Date.parse("2026-03-01T10:00:00Z"));
});

test("1Password", () => {
  const e = fixture("1password.csv");
  assert.equal(e.from, "1Password");
  assert.deepEqual(e.logins.map((l) => [l.title, l.origins, l.username]), [["Bluesky", ["https://bsky.app"], "rosa.example.com"]]);
});

test("a comma in an address doesn't make two", () => {
  const e = readExport("name,login_uri,login_username,login_password\nMaps,\"https://a.example/x,y/z,https://b.example\",u,p\n");
  assert.deepEqual(e.logins[0]!.origins, ["https://a.example", "https://b.example"]);
});

test("other files say what's wrong", () => {
  assert.throws(() => readExport("date,amount\n1,2\n"), /isn't an export of passwords/);
  assert.throws(() => readExport(""), ExportError);
  assert.throws(() => readExport('{"encrypted": true, "data": "x"}'), /encrypted/);
  assert.throws(() => readExport('{"items": 3}'), /isn't a Bitwarden export/);
  assert.throws(() => readExport('{"items": ['), ExportError);
  assert.throws(() => readExport("[null]"), ExportError);
  assert.ok(maybeExport("Passwords.CSV") && maybeExport("bitwarden.json") && !maybeExport("photo.jpg"));
});

test("an export reads back as it was", () => {
  const login = { id: "1", title: "Wiki, the", origins: ["https://a.example", "https://b.example"], username: "rosa", password: ' "x",\n', notes: "two\nlines", created: 0, modified: 0 };
  const bare = { ...login, id: "2", title: "Card", origins: [], notes: "" };
  const back = readExport(toChromeCsv([login, bare]));
  assert.equal(back.from, "Chrome");
  assert.deepEqual(back.logins.map((l) => [l.title, l.origins, l.username, l.password, l.notes]), [
    ["Wiki, the", login.origins, "rosa", login.password, "two\nlines"],
    ["Card", [], "rosa", login.password, ""],
  ]);
});
