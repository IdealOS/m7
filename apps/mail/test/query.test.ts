import assert from "node:assert/strict";
import { test } from "node:test";

import { threadOf, type Thread } from "../src/mail.ts";
import { ago, choosesMailbox, clauseProblem, dayFrom, lookups, matcher, parseQuery, queriesFrom, queryText, saveProblem, sentTo, withQuery, type Known } from "../src/query.ts";

const NOW = new Date(2026, 11, 30, 12).getTime();
const DAY = 86_400_000;
let made = 0;
const thread = (data: Record<string, unknown>): Thread =>
  threadOf({ id: `t${++made}`, type: "Thread", created: 0, updated: 0, data: { threadId: `T${made}`, subject: "", snippet: "", from: [], date: NOW, count: 1, unread: 0, labels: ["INBOX"], ...data } });
const known = (more: Partial<Known> = {}): Known => ({ labelIds: (n) => (n === "book club" ? ["L1"] : []), found: () => undefined, me: "Me@Example.com", now: NOW, ...more });
const is = (query: string, t: Thread, more: Partial<Known> = {}) => matcher(parseQuery(query), known(more))(t);
const short = (query: string) => parseQuery(query).map((c) => `${c.or ? "|" : ""}${c.not ? "!" : ""}${c.field}=${c.value}`);

test("a search is read into its terms", () => {
  assert.deepEqual(short("from:rosa lunch -is:read"), ["from=rosa", "text=lunch", "!is=read"]);
  assert.deepEqual(short('subject:"book club" "on friday"'), ["subject=book club", "text=on friday"]);
  assert.deepEqual(short("from:rosa OR from:theo is:unread"), ["from=rosa", "|from=theo", "is=unread"]);
  assert.deepEqual(short("FROM:rosa or"), ["from=rosa", "text=or"], "only OR in capitals is one");
  assert.deepEqual(short("  "), []);
});

test("what's still being typed, or isn't a term, does no harm", () => {
  assert.deepEqual(short("from: lunch"), ["text=lunch"]);
  assert.deepEqual(short('subject:"book cl'), ["subject=book cl"]);
  assert.deepEqual(short("OR lunch OR"), ["text=lunch"]);
  assert.deepEqual(short("https://a.example re: - text:x"), ["text=https://a.example", "text=re:", "text=-", "text=text:x"]);
});

test("clauses are written so that they read back the same", () => {
  for (const q of ["from:rosa OR from:theo -is:read", '"on friday" lunch', 'label:"book club" newer_than:7d', '-"from:rosa"', '"OR" "-x"', "https://a.example"]) {
    assert.equal(queryText(parseQuery(q)), q);
    assert.deepEqual(parseQuery(queryText(parseQuery(q))), parseQuery(q));
  }
  assert.equal(queryText([{ field: "from", value: " ", not: false, or: false }, { field: "text", value: 'say "hi"', not: false, or: true }]), '"say hi"');
});

test("every term must match, but one of those joined by OR is enough", () => {
  const t = thread({ from: [{ name: "Rosa Mendes", address: "rosa@example.com" }], subject: "Lunch on Friday?", unread: 1 });
  assert.equal(is("from:rosa lunch", t), true);
  assert.equal(is("from:rosa dinner", t), false);
  assert.equal(is("from:theo OR from:rosa is:unread", t), true);
  assert.equal(is("from:theo OR from:rosa is:read", t), false);
  assert.equal(is("from:rosa -subject:lunch", t), false);
  assert.equal(is("", t), true);
});

test("each term matches what it says", () => {
  const t = thread({ from: [{ address: "me@example.com" }], labels: ["INBOX", "L1", "STARRED"], attachments: true, date: NOW - 3 * DAY });
  for (const q of ["from:me", 'label:"book club"', "is:starred", "is:read", "has:attachment", "in:inbox", "newer_than:4d", "older_than:2d", "after:2026/12/27", "before:2026-12-28", "in:anywhere"]) assert.equal(is(q, t), true, q);
  for (const q of ["label:other", "is:unread", "in:sent", "newer_than:2d", "after:2026-12-28", "before:2026-12-27", "is:odd", "has:odd", "after:soon", "in:label"]) assert.equal(is(q, t), false, q);
});

test("spam and trash match only if they're asked for", () => {
  const t = thread({ labels: ["SPAM"] });
  assert.equal(is("in:spam", t), true);
  assert.equal(is("in:inbox", t), false);
  assert.equal(choosesMailbox(parseQuery("in:spam lunch")), true);
  assert.equal(choosesMailbox(parseQuery("-in:spam lunch")), false);
});

test("who it's to and its whole text are looked up, and nothing matches till then", () => {
  const t = thread({});
  assert.deepEqual(lookups(parseQuery("to:Rosa body:tram -to:rosa is:read")), ["to:rosa", "body:tram"]);
  assert.equal(is("-to:rosa", t), false, "not known yet");
  assert.equal(is("to:rosa", t, { found: () => new Set([t.threadId]) }), true);
  assert.equal(is("-to:rosa", t, { found: () => new Set() }), true);
});

test("days and lengths of time", () => {
  assert.equal(dayFrom("2026-12-30"), new Date(2026, 11, 30).getTime());
  assert.equal(dayFrom("2026-02-30"), null);
  assert.equal(dayFrom("yesterday"), null);
  assert.equal(ago("2w", NOW), NOW - 14 * DAY);
  assert.equal(ago("1y", NOW), new Date(2025, 11, 30, 12).getTime());
  assert.equal(ago("7", NOW), null);
});

test("a value that can't be is told", () => {
  const clause = (q: string) => clauseProblem(parseQuery(q)[0]!);
  assert.equal(clause("from:rosa"), "");
  assert.match(clause("is:odd"), /unread, read, starred/);
  assert.match(clause("after:soon"), /needs a day/);
  assert.match(clause("newer_than:week"), /7d/);
});

test("saved searches are kept by name, and one can be renamed", () => {
  const all = queriesFrom([{ name: "Trams", query: "tram" }, { name: " Books ", query: "book" }, { name: "" }, 4, null]);
  assert.deepEqual(all, [{ name: "Books", query: "book" }, { name: "Trams", query: "tram" }]);
  assert.deepEqual(withQuery(all, { name: "Tickets", query: "tram" }, "Trams").map((q) => q.name), ["Books", "Tickets"]);
  assert.match(saveProblem("books", [], all, "Trams"), /already/);
  assert.equal(saveProblem("Books", parseQuery("x"), all, "Books"), "");
  assert.match(saveProblem(" ", [], all, null), /name/);
});

test("an email is to someone if it was sent or copied to them, not if it only names them", () => {
  const email = { to: [{ address: "rosa@example.com", name: "Rosa Mendes" }], cc: [{ address: "theo@example.com" }] };
  assert.equal(sentTo(email, "mendes"), true);
  assert.equal(sentTo(email, "theo@example.com"), true);
  assert.equal(sentTo(email, "priya"), false);
  assert.equal(sentTo({}, "rosa"), false);
});
