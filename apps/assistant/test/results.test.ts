import assert from "node:assert/strict";
import { test } from "node:test";

import type { Hit } from "moxonkit";
import type { Match } from "../src/match.ts";
import { choosable, context, Latest, OneAtATime, openersOf, PER_KIND, rows, searchesDocs, shortened, when, NO_ACTIONS } from "../src/results.ts";

const NOW = new Date(2026, 11, 12, 18).getTime();
const DAY = 86_400_000;

const hit = (id: string, type: string, title: string, extra: Partial<Hit> = {}): Hit => ({
  id,
  type,
  updated: NOW,
  matched: "title",
  title,
  ...extra,
});

const mail: Match = { app: { id: "org.moxon-os.mail", name: "Mail" }, score: 900 };

test("documents are searched from the second letter", () => {
  assert.equal(searchesDocs("m"), false);
  assert.equal(searchesDocs(" m "), false);
  assert.equal(searchesDocs("ma"), true);
  assert.equal(searchesDocs("m a"), true);
});

test("apps come first, then documents grouped by kind in a fixed order, a few of each", () => {
  const hits = [
    hit("t1", "Todo", "Mail the forms"),
    hit("e1", "Email", "Lunch?"),
    hit("e2", "Email", "Re: Lunch?"),
    hit("e3", "Email", "Lunch photos"),
    hit("e4", "Email", "Lunch again"),
    hit("c1", "Contact", "Marta Lund"),
    hit("x1", "MailAccount", "not searched, not shown"),
  ];
  const list = rows([mail], NO_ACTIONS, hits, new Map([["Email", "Mail"]]), NOW);
  assert.deepEqual(
    list.map((r) => (r.kind === "heading" ? `# ${r.text}` : r.kind === "app" ? r.name : r.title)),
    ["# Apps", "Mail", "# Contacts", "Marta Lund", "# Mail", "Lunch?", "Re: Lunch?", "Lunch photos", "# To-dos", "Mail the forms"],
  );
  assert.equal(list.filter((r) => r.kind === "doc" && r.type === "Email").length, PER_KIND);
  const email = list.find((r) => r.kind === "doc" && r.id === "e1");
  assert.ok(email?.kind === "doc" && email.app === "Mail");
  const todo = list.find((r) => r.kind === "doc" && r.id === "t1");
  assert.ok(todo?.kind === "doc" && todo.app === undefined, "no app opens to-dos yet");
});

test("headings aren't chosen", () => {
  const list = rows([mail], NO_ACTIONS, [hit("c1", "Contact", "Marta")], new Map(), NOW);
  assert.deepEqual(choosable(list).map((r) => r.key), ["a:org.moxon-os.mail", "d:c1"]);
  assert.deepEqual(rows([], NO_ACTIONS, [], new Map(), NOW), []);
});

test("a document's context is its snippet, or else when it changed", () => {
  assert.equal(context(hit("1", "Email", "x", { matched: "body", snippet: "…we could  meet\nat noon…" }), NOW), "…we could meet at noon…");
  assert.equal(context(hit("1", "Email", "x"), NOW), "today");
  assert.equal(when(NOW - DAY, NOW, "en-US"), "yesterday");
  assert.equal(when(NOW - 3 * DAY, NOW, "en-US"), "3 days ago");
  const at = (y: number, m: number, d: number, h = 0) => new Date(y, m - 1, d, h).getTime();
  assert.equal(when(at(2026, 12, 12), NOW, "en-US"), "today", "from midnight here, not in UTC");
  assert.equal(when(at(2026, 12, 11, 23), NOW, "en-US"), "yesterday");
  assert.equal(when(at(2026, 1, 5), NOW, "en-US"), "Jan 5");
  assert.equal(when(at(2025, 1, 5), NOW, "en-US"), "Jan 5, 2025");
  assert.equal(when(at(2026, 1, 5), NOW, "de-DE"), "5. Jan.");
  assert.equal(when(NOW - DAY, NOW, "de-DE"), "gestern");
  assert.equal(shortened("Mark where the tomatoes go, and the marigolds by the fence.", 30), "Mark where the tomatoes go…");
  assert.equal(shortened("short", 30), "short");
  const [, untitled] = rows([], NO_ACTIONS, [hit("1", "Todo", "")], new Map(), NOW);
  assert.ok(untitled?.kind === "doc" && untitled.title === "Untitled");
});

test("the app that opens a type is the first by id, as session picks", () => {
  const openers = openersOf([
    { data: { id: "org.moxon-os.reader", name: "Reader", opens: ["Document"] } },
    { data: { id: "org.moxon-os.editor", name: "Editor", opens: ["TextDocument", "Document"] } },
    { data: { id: "org.moxon-os.mail", name: "Mail" } },
  ]);
  assert.deepEqual([...openers], [
    ["TextDocument", "Editor"],
    ["Document", "Editor"],
  ]);
});

test("an answer to an older query is dropped", () => {
  const latest = new Latest();
  const first = latest.ask();
  const second = latest.ask();
  assert.equal(latest.fresh(first), false);
  assert.equal(latest.fresh(second), true);
});

test("searches run one at a time, and only the newest waiting one runs next", async () => {
  const ran: string[] = [];
  const ends: (() => void)[] = [];
  const one = new OneAtATime<string>((q) => {
    ran.push(q);
    return new Promise<void>((done) => ends.push(done));
  });
  one.ask("ma");
  one.ask("mar");
  one.ask("mart");
  assert.deepEqual(ran, ["ma"], "the rest wait");
  ends.shift()?.();
  await new Promise((r) => setTimeout(r, 0));
  assert.deepEqual(ran, ["ma", "mart"], "only the newest");
  ends.shift()?.();
  await new Promise((r) => setTimeout(r, 0));
  one.ask("marta");
  assert.deepEqual(ran, ["ma", "mart", "marta"], "idle again: runs at once");
});

test("the window's actions come after the apps, under its title, with their keys", () => {
  const actions = [{ action: "mail.archive", label: "Archive", keys: "⇧⌘A", enabled: true }, { action: "x.y", label: "Arrange", enabled: true }];
  const list = rows([mail], { title: "Mail", actions }, [hit("c1", "Contact", "Arne")], new Map(), NOW);
  assert.deepEqual(list.map((r) => r.key), ["h:apps", "a:org.moxon-os.mail", "h:actions", "x:mail.archive", "x:x.y", "h:Contact", "d:c1"]);
  assert.deepEqual(list[2], { kind: "heading", key: "h:actions", text: "Mail" });
  assert.deepEqual(list[3], { kind: "action", key: "x:mail.archive", id: "mail.archive", title: "Archive", keys: "⇧⌘A" });
});
