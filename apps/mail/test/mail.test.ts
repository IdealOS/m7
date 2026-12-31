import assert from "node:assert/strict";
import { test } from "node:test";

import type { Doc } from "moxonkit";
import {
  openFailure,
  opensHere,
  summarizeParams,
  summaryFailure,
  boxFor,
  classifyFailure,
  classifyParams,
  printPage,
  dateText,
  emailOf,
  hasWebPictures,
  forwardDraft,
  inMailbox,
  htmlImages,
  labelBoxes,
  linkAction,
  MAILBOXES,
  matches,
  matchingLabels,
  moveToLabel,
  toggleLabel,
  parseAddresses,
  outboxEmail,
  pastedFiles,
  freeName,
  MAX_DRAFT_FILES,
  relabeled,
  replyDraft,
  statusText,
  storageText,
  sizeText,
  threadOf,
  unreadCounts,
  threadReader,
  htmlKey,
  refusedText,
  who,
  words,
  type Thread,
  loadProblem,
  edited,
  newDraft,
  nextTextScale,
  TEXT_SCALES,
  textScaleFrom,
} from "../src/mail.ts";
import { dayText, timeText } from "../../../sdk/src/date.ts";
// Intl gives U+202F before AM/PM in app-host, a plain space in Node.
const plain = (s: string) => s.replace(/\u202f/g, " ");


const doc = (type: string, data: Record<string, unknown>, id = "d1"): Doc => ({ id, type, created: 0, updated: 0, data });
const box = (key: string) => MAILBOXES.find((m) => m.key === key)!;
const thread = (labels: string[], unread = 0): Thread =>
  threadOf(doc("Thread", { threadId: "t", labels, unread, from: [{ name: "Rosa Mendes", address: "rosa@example.com" }] }));

test("threads are in the mailboxes their labels say, spam and trash only in their own", () => {
  const inbox = thread(["INBOX", "UNREAD"], 1);
  const archived = thread(["Label_1"]);
  const trashed = thread(["INBOX", "TRASH"]);
  assert.ok(inMailbox(inbox, box("INBOX")) && inMailbox(inbox, box("ALL")));
  assert.ok(!inMailbox(archived, box("INBOX")) && inMailbox(archived, box("ALL")));
  assert.ok(!inMailbox(trashed, box("INBOX")) && !inMailbox(trashed, box("ALL")) && inMailbox(trashed, box("TRASH")));

  const labels = labelBoxes([
    doc("Label", { gmailId: "Label_2", name: "Travel", kind: "user" }),
    doc("Label", { gmailId: "INBOX", name: "INBOX", kind: "system" }),
    doc("Label", { gmailId: "Label_1", name: "Receipts", kind: "user" }),
  ]);
  assert.deepEqual(labels.map((l) => l.name), ["Receipts", "Travel"], "the user's own, by name");
  assert.ok(inMailbox(archived, labels[0]));
});

test("the label picker finds labels by name, and toggles or moves", () => {
  const labels = labelBoxes([
    doc("Label", { gmailId: "Label_1", name: "Receipts", kind: "user" }),
    doc("Label", { gmailId: "Label_2", name: "Travel/Lisbon", kind: "user" }),
    doc("Label", { gmailId: "Label_3", name: "Travel", kind: "user" }),
  ]);
  assert.deepEqual(matchingLabels(labels, "").map((l) => l.name), ["Receipts", "Travel", "Travel/Lisbon"]);
  assert.deepEqual(matchingLabels(labels, "TRAV lis").map((l) => l.key), ["Label_2"]);
  const t = thread(["INBOX", "Label_1"]);
  assert.deepEqual(toggleLabel(t, "Label_1"), { add: [], remove: ["Label_1"] }, "on: off");
  assert.deepEqual(toggleLabel(t, "Label_3"), { add: ["Label_3"], remove: [] }, "off: on");
  assert.deepEqual(moveToLabel("Label_3"), { add: ["Label_3"], remove: ["INBOX"] });
});

test("rows say who wrote, in short, and match searches on what they show", () => {
  const t = threadOf(
    doc("Thread", {
      subject: "Lunch",
      snippet: "by the river",
      from: [{ name: "Rosa Mendes", address: "rosa@example.com" }, { address: "you@example.com" }, { address: "theo@example.org" }],
    }),
  );
  assert.equal(who(t, "You@Example.com"), "Rosa, me, theo");
  const one = threadOf(doc("Thread", { from: [{ name: "The Corner Bookshop", address: "orders@example.com" }], snippet: "Order\n\n4471" }));
  assert.equal(who(one, "you@example.com"), "The Corner Bookshop", "one sender, in full");
  assert.equal(one.snippet, "Order 4471", "on one line");
  assert.ok(matches(t, words("RIVER rosa")));
  assert.ok(!matches(t, words("river ben")));
  assert.equal(threadOf(doc("Thread", { from: "nonsense", count: "3" })).count, 0, "odd data reads as nothing");
});

test("dates read briefly by how recent they are", () => {
  const now = new Date(2026, 10, 30, 15, 0).getTime();
  assert.equal(dateText(new Date(2026, 10, 30, 9, 5).getTime(), now, "en-GB"), "9:05");
  assert.equal(dateText(new Date(2026, 10, 28, 9, 5).getTime(), now, "en-GB"), "28 Nov");
  assert.equal(dateText(new Date(2025, 2, 4).getTime(), now, "en-GB"), "4 Mar 2025");
  assert.equal(plain(dateText(new Date(2026, 10, 30, 9, 5).getTime(), now, "en-US")), "9:05 AM");
  assert.equal(dateText(new Date(2026, 10, 28, 9, 5).getTime(), now, "en-US"), "Nov 28");
  assert.deepEqual([sizeText(800), sizeText(5120), sizeText(2_480_133)], ["800 B", "5 KB", "2.4 MB"]);
  assert.equal(sizeText(2_480_133, "de-DE"), "2,4 MB");
});

test("typed addresses split on commas outside quotes and angle brackets", () => {
  assert.deepEqual(parseAddresses(`Rosa Mendes <rosa@example.com>; "Lee, Bo" <bo@example.org>, c@example.net, , nope`), {
    ok: [
      { name: "Rosa Mendes", address: "rosa@example.com" },
      { name: "Lee, Bo", address: "bo@example.org" },
      { address: "c@example.net" },
    ],
    bad: ["nope"],
  });
});

const email = emailOf(
  doc(
    "Email",
    {
      threadId: "t1",
      subject: "Lunch on Friday?",
      from: { name: "Rosa Mendes", address: "rosa@example.com" },
      to: [{ address: "you@example.com" }, { name: "Theo Park", address: "theo@example.org" }],
      cc: [{ address: "priya@example.com" }],
      date: new Date(2026, 10, 28, 12, 30).getTime(),
      text: "Are you free?\n\nRosa",
    },
    "e1",
  ),
);

test("a reply goes to the sender, a reply to all to everyone else too, quoting the email", () => {
  const r = replyDraft(email, "you@example.com", false);
  assert.deepEqual([r.to, r.cc, r.subject, r.replyTo], ["Rosa Mendes <rosa@example.com>", "", "Re: Lunch on Friday?", "e1"]);
  assert.ok(r.text.endsWith("Rosa Mendes wrote:\n> Are you free?\n>\n> Rosa"), r.text);
  const all = replyDraft(email, "you@example.com", true);
  assert.equal(all.cc, "Theo Park <theo@example.org>, priya@example.com");
  // Replying to what you sent goes to whom you sent it.
  const mine = { ...email, from: { address: "you@example.com" }, subject: "Re: Lunch" };
  assert.deepEqual([replyDraft(mine, "you@example.com", false).to, replyDraft(mine, "you@example.com", false).subject], [
    "Theo Park <theo@example.org>",
    "Re: Lunch",
  ]);

  const f = forwardDraft(email);
  assert.equal(f.subject, "Fwd: Lunch on Friday?");
  assert.ok(f.text.includes("From: Rosa Mendes <rosa@example.com>\n") && f.text.endsWith("Are you free?\n\nRosa"));
  assert.equal(f.replyTo, undefined);
});

test("a draft becomes an outbox email only with someone to send it to and every address an address", () => {
  const draft = { title: "", to: "Rosa <rosa@example.com>", cc: "", subject: " Hi ", text: "Hello" };
  assert.deepEqual(outboxEmail({ ...draft, to: "" }, "you@example.com", 5, "outbox-1"), { problem: "Who is it to?" });
  assert.deepEqual(outboxEmail({ ...draft, to: "rosa@example.com, oops" }, "you@example.com", 5, "outbox-1"), { problem: "Not an address: oops" });
  assert.deepEqual(outboxEmail({ ...draft, replyTo: "e1", threadId: "t1" }, "you@example.com", 5, "outbox-1"), {
    data: {
      outbox: true, from: { address: "you@example.com" }, to: [{ name: "Rosa", address: "rosa@example.com" }], cc: [],
      subject: "Hi", text: "Hello", date: 5, threadId: "t1", labels: ["SENT"], read: true, replyTo: { $link: "e1" },
    },
  });
  const fresh = outboxEmail(draft, "you@example.com", 5, "outbox-1");
  assert.ok("data" in fresh && fresh.data.threadId === "outbox-1" && !("replyTo" in fresh.data), "something new, in its own thread");
});

test("changing labels writes them pending, and nothing when nothing changes", () => {
  assert.deepEqual(relabeled(["INBOX", "UNREAD"], [], ["INBOX", "UNREAD"]), { labels: [], read: true, pending: true });
  assert.deepEqual(relabeled(["INBOX"], ["STARRED"], []), { labels: ["INBOX", "STARRED"], read: true, pending: true });
  assert.equal(relabeled(["INBOX"], ["INBOX"], ["SPAM"]), null);
});

test("how much is stored, and how far back", () => {
  const acct = (data: Record<string, unknown>) => doc("MailAccount", { address: "you@example.com", ...data });
  const back = new Date(2026, 9, 29, 12).getTime();
  assert.equal(storageText(acct({})), "", "before the first sync");
  assert.equal(storageText(acct({ stored: { emails: 2000, bytes: 193_000_000 }, backfill: { before: back } })), `2,000 emails · 184.1 MB · back to ${dayText(back)}, getting older mail…`);
  assert.equal(storageText(acct({ stored: { emails: 1, bytes: 900 }, backfill: { before: back, done: true } })), `1 email · 900 B · back to ${dayText(back)}`);
});

test("the status line reads the account's document", () => {
  const acct = (data: Record<string, unknown>) => doc("MailAccount", { address: "you@example.com", ...data });
  const now = new Date(2026, 10, 30, 15, 0).getTime();
  assert.match(statusText(undefined, now), /Not signed in/);
  assert.match(statusText(acct({ signedOut: true }), now), /Not signed in/);
  assert.equal(statusText(acct({ syncing: true }), now, { done: 300, total: 2000, unit: "items" }), "Syncing 300 of 2000…");
  assert.equal(statusText(acct({ syncing: true }), now), "Syncing…");
  assert.equal(statusText(acct({ error: "can't reach Gmail" }), now), "Couldn't sync: can't reach Gmail");
  assert.equal(statusText(acct({ lastSync: new Date(2026, 10, 30, 9, 5).getTime() }), now), `Up to date · last change ${timeText(new Date(2026, 10, 30, 9, 5).getTime())}`);
});

test("a live query that failed is shown, not left as an empty list", () => {
  assert.equal(loadProblem([undefined, undefined]), "");
  const tooBig = new Error("limit_exceeded: a 6391066 byte message; the most is 4194304");
  assert.equal(loadProblem([tooBig, undefined]), `Couldn’t load mail: ${tooBig.message}`);
  assert.equal(loadProblem([undefined, new Error("denied")]), "Couldn’t load mail: denied");
});

test("unread threads are counted once over, each mailbox's as its list shows them", () => {
  const labels = labelBoxes([doc("Label", { gmailId: "Label_1", name: "Receipts", kind: "user" })]);
  const boxes = [...MAILBOXES, ...labels];
  const threads = [
    thread(["INBOX", "UNREAD", "Label_1"], 2),
    thread(["INBOX"]),
    thread(["Label_1", "UNREAD"], 1),
    thread(["INBOX", "TRASH", "UNREAD"], 1),
    thread(["SPAM", "UNREAD", "Label_1"], 1),
    thread(["TRASH", "SPAM", "UNREAD"], 1),
  ];
  const counts = unreadCounts(threads, boxes);
  for (const b of boxes) assert.equal(counts.get(b.key), threads.filter((t) => t.unread > 0 && inMailbox(t, b)).length, b.name);
  assert.deepEqual([counts.get("INBOX"), counts.get("Label_1")], [1, 2]);
});

test("a document that didn't change is the same thread, not one read again", () => {
  const read = threadReader();
  const [a, b] = [doc("Thread", { threadId: "a" }, "a"), doc("Thread", { threadId: "b" }, "b")];
  const before = [a, b].map(read);
  const after = [{ ...a, data: { threadId: "a", unread: 1 } }, b].map(read);
  assert.equal(after[0].unread, 1);
  assert.notEqual(after[0], before[0]);
  assert.equal(after[1], before[1]);
});

test("reading, labelling or starring an email doesn't fetch its HTML again; new contents do", () => {
  const email = (data: Record<string, unknown>, id = "e1") => htmlKey(emailOf(doc("Email", { text: "Hi", labels: ["INBOX", "UNREAD"], read: false, ...data }, id)));
  const opened = email({});
  assert.equal(email({ labels: ["INBOX"], read: true, pending: true }), opened);
  assert.equal(email({ labels: ["STARRED"], category: "personal", showWebImages: true }), opened);
  assert.notEqual(email({}, "e2"), opened);
  assert.notEqual(email({ text: "Hi again" }), opened);
  assert.notEqual(email({ outbox: true }), opened);
});

test("a change Gmail refused is said once, until the next change", () => {
  const account = doc("MailAccount", { refused: { at: 500, subject: "Lunch", why: "no such label" } });
  assert.equal(refusedText(account, 400), "Gmail refused the change to “Lunch”, so it was put back: no such label");
  assert.equal(refusedText(account, 500), "");
  assert.equal(refusedText(doc("MailAccount", {}), 0), "");
  assert.equal(refusedText(undefined, 0), "");
});

test("a mailto link starts a message, a web link is opened, and anything else does nothing", () => {
  const mail = linkAction("mailto:ada%40example.com?subject=Hello%20there&body=Hi");
  assert.equal(mail?.kind, "compose");
  if (mail?.kind === "compose") {
    assert.equal(mail.draft.to, "ada@example.com");
    assert.equal(mail.draft.subject, "Hello there");
    assert.equal(mail.draft.text, "Hi");
  }
  assert.deepEqual(linkAction("https://example.com/a?b=c"), { kind: "open", href: "https://example.com/a?b=c" });
  assert.equal(linkAction("ftp://example.com"), null);
  const bad = linkAction("mailto:%E0%A4%A");
  assert.ok(bad?.kind === "compose" && bad.draft.to === "%E0%A4%A", "a bad escape is kept as written");
});

test("an email's inline pictures are blob hashes by Content-ID", () => {
  const hash = "ab".repeat(32);
  assert.deepEqual(htmlImages({ "logo@x": { $blob: hash }, bad: { $blob: "nope" }, link: { $link: "d1" } }), { "logo@x": hash });
  assert.deepEqual(htmlImages(undefined), {});
  assert.deepEqual(htmlImages([1]), {});
});

test("pictures from the web are found in a tree, and kept by URL once fetched", () => {
  const remote = { nodes: [{ role: "Document" }, { kind: { Image: { src: { Remote: "https://shop.example/a.png" }, alt: "" } } }] };
  const inline = { nodes: [{ kind: { Image: { src: { Cid: "logo@x" }, alt: "" } } }, { kind: { Text: "hi" } }] };
  assert.equal(hasWebPictures(remote), true);
  assert.equal(hasWebPictures(inline), false);
  assert.equal(hasWebPictures(null), false);
  assert.equal(hasWebPictures({ nodes: "no" }), false);
  const hash = "cd".repeat(32);
  const e = emailOf(doc("Email", { from: { address: "a@example.com" }, showWebImages: true, webImages: { "https://shop.example/a.png": { $blob: hash } } }, "e2"));
  assert.deepEqual([e.showWebImages, e.webImages], [true, { "https://shop.example/a.png": hash }]);
  assert.equal(emailOf(doc("Email", { from: { address: "a@example.com" } }, "e3")).showWebImages, false);
});

test("an email prints with who it's from, to and when above it", () => {
  const e = emailOf(doc("Email", { from: { name: "Ann", address: "ann@example.com" }, to: [{ address: "bo@example.com" }], subject: "Hi", text: "Hello" }, "p1"));
  const plain = printPage(e, null, {});
  assert.deepEqual([plain.title, plain.text, plain.html], ["Hi", "Hello", undefined]);
  assert.deepEqual(plain.heading?.map((l) => l.label), ["From:", "To:", "Date:"], "no Cc line without one");
  assert.match(plain.heading![0].text, /Ann.*ann@example\.com/);
  const tree = { nodes: [] };
  const rich = printPage(e, tree, { "logo@x": "ab" });
  assert.deepEqual([rich.html, rich.images, rich.text], [tree, { "logo@x": "ab" }, undefined]);
  assert.equal(printPage({ ...e, subject: "", text: "" }, null, {}).title, "(no subject)");
});

test("text sizes step through the list and stop at its ends", () => {
  assert.equal(nextTextScale(1, 1), 1.15);
  assert.equal(nextTextScale(1, -1), 0.85);
  assert.equal(nextTextScale(0.85, -1), 0.85);
  assert.equal(nextTextScale(TEXT_SCALES.at(-1)!, 1), 2);
  assert.equal(textScaleFrom(1.5), 1.5);
  assert.equal(textScaleFrom(40), 1);
  assert.equal(textScaleFrom(undefined), 1);
});

test("a draft is only edited once something in it changed from how it started", () => {
  const start = { ...newDraft(), to: "ada@example.com" };
  assert.equal(edited({ ...start }, start), false);
  assert.equal(edited({ ...start, text: "Hi" }, start), true);
  assert.equal(edited({ ...start, to: "" }, start), true);
  assert.equal(edited({ ...start, attachments: [{ name: "a.png", type: "image/png", blob: "ab".repeat(32) }] }, start), true);
});

test("a pasted picture becomes a file to send, named for its type, and only so many", () => {
  const image = { blob: "ab".repeat(32), mime: "image/jpeg", width: 4, height: 3 };
  assert.deepEqual(pastedFiles({ text: "Paris", image }, []), [{ name: "Picture.jpg", type: "image/jpeg", blob: image.blob }]);
  const have = [{ name: "Picture.jpg", type: "image/jpeg", blob: "cd".repeat(32) }];
  assert.equal(pastedFiles({ text: "", image }, have)[0].name, "Picture 2.jpg", "a name of its own");
  assert.equal(pastedFiles({ text: "", image: { ...image, mime: "image/png" } }, [])[0].name, "Picture.png");
  assert.deepEqual(pastedFiles({ text: "just text" }, []), [], "text goes in the field, not here");
  const full = Array.from({ length: MAX_DRAFT_FILES }, (_, i) => ({ name: `${i}`, type: "x/y", blob: "ab".repeat(32) }));
  assert.deepEqual(pastedFiles({ text: "", image }, full), [], "no room");
  assert.equal(freeName("notes", ["notes", "notes 2"]), "notes 3");
  const files = [
    { name: "plan.pdf", mime: "application/pdf", size: 13, blob: "ef".repeat(32) },
    { name: "plan.pdf", mime: "application/pdf", size: 20, blob: "01".repeat(32) },
  ];
  assert.deepEqual(pastedFiles({ text: "plan.pdf\nplan.pdf", files }, []), [
    { name: "plan.pdf", type: "application/pdf", blob: "ef".repeat(32), size: 13 },
    { name: "plan 2.pdf", type: "application/pdf", blob: "01".repeat(32), size: 20 },
  ], "files copied in Files, each with a name of its own");
  assert.equal(pastedFiles({ text: "", files }, full.slice(1)).length, 1, "as many as there's room for");
  assert.equal(freeName(".bashrc", [".bashrc"]), ".bashrc 2", "a leading dot isn't an ending");
});

test("a draft's files go in its outbox email by blob", () => {
  const draft = {
    title: "", to: "rosa@example.com", cc: "", subject: "", text: "",
    attachments: [{ name: "Picture.jpg", type: "image/jpeg", blob: "ab".repeat(32) }, { name: "a.pdf", type: "application/pdf", blob: "cd".repeat(32), size: 99 }],
  };
  const out = outboxEmail(draft, "you@example.com", 5, "outbox-1");
  assert.ok("data" in out);
  assert.deepEqual(out.data.attachments, [
    { name: "Picture.jpg", type: "image/jpeg", blob: { $blob: "ab".repeat(32) } },
    { name: "a.pdf", type: "application/pdf", size: 99, blob: { $blob: "cd".repeat(32) } },
  ]);
  const plain = outboxEmail({ ...draft, attachments: [] }, "you@example.com", 5, "outbox-1");
  assert.ok("data" in plain && !("attachments" in plain.data));
});

test("an email opened from elsewhere shows in a mailbox that has its thread", () => {
  const thread = (labels: string[]) => threadOf(doc("Thread", { threadId: "t", labels }));
  const sent = box("SENT");
  assert.equal(boxFor(thread(["INBOX", "SENT"]), sent, MAILBOXES).key, "SENT", "the mailbox shown, if it's there");
  assert.equal(boxFor(thread(["INBOX"]), sent, MAILBOXES).key, "INBOX");
  assert.equal(boxFor(thread(["Label_1"]), box("INBOX"), MAILBOXES).key, "ALL", "archived");
  assert.equal(boxFor(thread(["TRASH", "INBOX"]), box("INBOX"), MAILBOXES).key, "TRASH");
});

test("classifying sends who, the subject and the start of the text, and keeps the category", () => {
  const e = emailOf(doc("Email", { from: { name: "Ann", address: "ann@example.com" }, subject: "Hi", text: "x".repeat(9000), category: "personal" }, "c1"));
  assert.equal(e.category, "personal");
  const p = classifyParams(e);
  assert.equal(p.from, "Ann <ann@example.com>");
  assert.equal(p.subject, "Hi");
  assert.equal(p.text.length, 6000);
  assert.equal(classifyParams(emailOf(doc("Email", { from: { address: "b@example.com" } }, "c2"))).from, "<b@example.com>");
  assert.equal(emailOf(doc("Email", { from: { address: "b@example.com" } }, "c3")).category, "");
  assert.match(classifyFailure("no_model", ""), /No language model/);
  assert.match(classifyFailure("failed", "boom"), /boom/);
});

test("a summary reads the subject, then the text, cut to what's sent", () => {
  const e = { subject: "Water off Tuesday", text: "x".repeat(8000) } as unknown as Parameters<typeof summarizeParams>[0];
  const p = summarizeParams(e);
  assert.ok(p.text.startsWith("Water off Tuesday\n\nxxx"));
  assert.equal(p.text.length, 6000);
  assert.match(summaryFailure("no_model", ""), /can't be summarized/);
  assert.match(summaryFailure("failed", "boom"), /couldn't be summarized: boom/);
});

test("PDF, Word, Excel and CSV attachments open, by their type or their name", () => {
  assert.equal(opensHere({ name: "menu.pdf", type: "application/pdf", size: 5120 }), true);
  assert.equal(opensHere({ name: "Invoice.PDF", type: "application/octet-stream", size: 9 }), true);
  assert.equal(opensHere({ name: "Budget.csv", type: "application/vnd.ms-excel", size: 9 }), true);
  assert.equal(opensHere({ name: "Costs.XLSX", type: "application/octet-stream", size: 9 }), true);
  assert.equal(opensHere({ name: "costs", type: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", size: 9 }), true);
  assert.equal(opensHere({ name: "budget", type: "text/csv", size: 9 }), true);
  assert.equal(opensHere({ name: "Letter.DOCX", type: "application/octet-stream", size: 9 }), true);
  assert.equal(opensHere({ name: "letter", type: "application/vnd.openxmlformats-officedocument.wordprocessingml.document", size: 9 }), true);
  assert.equal(opensHere({ name: "ridge.jpg", type: "image/jpeg", size: 9 }), false);
  assert.match(openFailure("menu.pdf", "busy", "an import is already running"), /while an import is running/);
  assert.equal(openFailure("menu.pdf", undefined, "boom"), "menu.pdf couldn't be opened: boom");
});
