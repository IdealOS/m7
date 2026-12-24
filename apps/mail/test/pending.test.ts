// Label changes shown before maild has summed the threads up again.

import assert from "node:assert/strict";
import { test } from "node:test";

import { inMailbox, MAILBOXES, type Thread } from "../src/mail.ts";
import { changed, dropped, WAIT, waiting, withChanges, type Changes } from "../src/pending.ts";

const thread = (threadId: string, labels: string[], unread = 0): Thread => ({
  id: `doc-${threadId}`,
  threadId,
  subject: "",
  snippet: "",
  from: [],
  date: 0,
  count: 1,
  unread,
  labels,
  attachments: false,
});
const none: Changes = new Map();
const box = (key: string) => MAILBOXES.find((b) => b.key === key)!;

test("an archived or deleted thread leaves the Inbox at once, and the others stay as they were", () => {
  const threads = [thread("a", ["INBOX"]), thread("b", ["INBOX"])];
  const inbox = (all: Changes) => withChanges(threads, all).filter((t) => inMailbox(t, box("INBOX"))).map((t) => t.threadId);
  assert.deepEqual(inbox(changed(none, "a", [], ["INBOX"], 0)), ["b"]);
  const trashed = changed(none, "a", ["TRASH"], ["INBOX"], 0);
  assert.deepEqual(inbox(trashed), ["b"]);
  assert.equal(inMailbox(withChanges(threads, trashed)[0], box("TRASH")), true);
  assert.equal(withChanges(threads, trashed)[1], threads[1]);
  assert.equal(withChanges(threads, none), threads);
});

test("undoing it, or failing to save it, puts it back", () => {
  const threads = [thread("a", ["INBOX", "work"])];
  const trashed = changed(none, "a", ["TRASH"], ["INBOX"], 0);
  assert.deepEqual(withChanges(threads, changed(trashed, "a", ["INBOX"], ["TRASH"], 1)), threads);
  assert.deepEqual(withChanges(threads, dropped(trashed, "a")), threads);
});

test("changes to one thread add up: read, then archived", () => {
  const both = changed(changed(none, "a", [], ["UNREAD"], 0), "a", [], ["INBOX"], 1);
  const [t] = withChanges([thread("a", ["INBOX"], 2)], both);
  assert.deepEqual([t.labels, t.unread], [[], 0]);
  const [u] = withChanges([thread("a", ["INBOX"])], changed(none, "a", ["UNREAD"], [], 0));
  assert.deepEqual([u.labels, u.unread], [["INBOX"], 1], "unread is a count, not a label");
});

test("a change waits until its thread shows it, or too long has passed", () => {
  const all = changed(none, "a", [], ["INBOX"], 1000);
  assert.equal(waiting(all, [thread("a", ["INBOX"])], 2000), all);
  assert.equal(waiting(all, [thread("a", [])], 2000).size, 0, "shown: new mail can put it back in the Inbox");
  assert.equal(waiting(all, [thread("a", ["INBOX"])], 1000 + WAIT).size, 0);
  assert.equal(waiting(all, [], 2000).size, 0, "gone");
});
