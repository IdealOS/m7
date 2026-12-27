import assert from "node:assert/strict";
import { test } from "node:test";

import type { Doc } from "@idealos/sdk";
import {
  accountOf,
  bannerText,
  COPY,
  byActivity,
  conversationOf,
  DELETE,
  deletePatch,
  EDIT,
  editPatch,
  faceFor,
  faceOf,
  firstSteps,
  formattedRuns,
  initialsOf,
  inView,
  matches,
  messageActions,
  messageOf,
  networkName,
  outboxMessage,
  photoAt,
  photosOf,
  previewText,
  quoteText,
  reactionOf,
  readPatch,
  statusLine,
  subtitle,
  textProblem,
  titleOf,
  toggledReactions,
  typingText,
  unreadIn,
  viewKey,
  viewsOf,
  words,
  type Conversation,
  kindsOf,
  personKey,
  serviceName,
} from "../src/chat.ts";

const doc = (type: string, data: Record<string, unknown>, id = "d1"): Doc => ({ id, type, created: 0, updated: 0, data });
const convo = (id: string, data: Record<string, unknown>): Conversation =>
  conversationOf(doc("Conversation", { account: { $link: "a" }, remoteId: `!${id}`, ...data }, id));

const ada = convo("ada", {
  name: "Ada Okafor",
  kind: "direct",
  network: "matrix",
  members: [{ id: "@ada:x", name: "Ada Okafor" }],
  lastMessage: { text: "I'll bring the harness", sender: "Ada Okafor", sent: 300 },
  unread: 1,
  encrypted: true,
  readUpTo: 100,
});
const general = convo("general", {
  name: "general",
  kind: "channel",
  network: "discord",
  space: { id: "!makers", name: "Makers Guild" },
  members: [{ id: "@dev:x", name: "Dev Sharma" }],
  memberCount: 4,
  lastMessage: { text: "Anyone have a spare tip?", sender: "Dev Sharma", sent: 500 },
  unread: 2,
  mentions: 1,
});
const club = convo("club", { name: "Book club", kind: "group", network: "imessage", unread: 3, muted: true, lastMessage: { text: "Hi", sender: "You", sent: 100 } });

test("documents read into conversations, sensibly when fields are missing or odd", () => {
  const bare = conversationOf(doc("Conversation", { remoteId: "!r", kind: "weird", unread: "lots" }));
  assert.equal(bare.kind, "direct");
  assert.equal(bare.unread, 0);
  assert.equal(bare.network, "matrix");
  assert.equal(bare.lastMessage, null);
  assert.equal(general.space?.name, "Makers Guild");
});

test("the rail has All, Direct, then each space; views pick their conversations", () => {
  const views = viewsOf([ada, general, club], []);
  assert.deepEqual(views.map(viewKey), ["all", "direct", "space:!makers"]);
  const space = views[2]!;
  assert.ok(inView(general, space) && !inView(ada, space));
  assert.ok(inView(ada, views[1]!) && !inView(general, views[1]!));
  assert.equal(unreadIn([ada, general, club], views[0]!), 2, "muted conversations aren't counted");
});

test("lists are newest first and searchable by name, member or message", () => {
  assert.deepEqual(byActivity([club, ada, general]).map((c) => c.id), ["general", "ada", "club"]);
  assert.ok(matches(general, words("dev SPARE")));
  assert.ok(!matches(general, words("dev lighthouse")));
});

test("rows read naturally", () => {
  assert.equal(titleOf(general), "# general");
  assert.equal(previewText(general), "Dev: Anyone have a spare tip?");
  assert.equal(previewText(ada), "I'll bring the harness", "a direct chat doesn't name the other person");
  assert.equal(previewText(club), "You: Hi");
  assert.equal(networkName("whatsapp"), "WhatsApp");
  assert.equal(networkName("zulip"), "Zulip");
  assert.equal(subtitle(ada, () => "online"), "Matrix · Online · Encrypted");
  assert.equal(subtitle(general, () => undefined), "Discord · 4 members");
});

test("opening marks read up to the newest message, once", () => {
  assert.deepEqual(readPatch(ada), { readUpTo: 300, pending: true });
  assert.equal(readPatch({ ...ada, readUpTo: 300, pending: true }), null, "already being marked");
  assert.equal(readPatch({ ...ada, unread: 0 }), null, "nothing to read");
});

test("the banner says what's wrong with accounts and bridges", () => {
  const ok = accountOf(doc("ChatAccount", { service: "dummy", user: "@me:x", bridges: [{ network: "signal", status: "connected" }] }));
  assert.equal(bannerText([ok]), "");
  assert.equal(bannerText([]), "", "what to do about none is said elsewhere");
  const broken = accountOf(
    doc("ChatAccount", {
      service: "matrix",
      user: "@me:x",
      signedOut: true,
      bridges: [
        { network: "imessage", status: "needsLogin" },
        { network: "whatsapp", status: "disconnected", error: "Phone offline" },
      ],
    }),
  );
  assert.equal(bannerText([broken]), "@me:x is signed out. iMessage needs you to sign in again. Phone offline");
});

test("without conversations it says how to get some", () => {
  const mac = accountOf(doc("ChatAccount", { service: "imessage", user: "a1", name: "Mac" }));
  assert.match(firstSteps(true, [], [])!.text, /sign in to a chat account, or turn on your Mac's messages/);
  assert.match(firstSteps(true, [mac], [])!.text, /choose which conversations/);
  assert.equal(firstSteps(true, [mac], [ada]), null);
  assert.equal(firstSteps(false, [], []), null);
});

const message = (data: Record<string, unknown>, id = "m1") =>
  messageOf(doc("Message", { conversation: { $link: "c" }, sent: 1, ...data }, id));

test("sending makes an outbox message with its own transaction id", () => {
  const r = outboxMessage("c", "  hello  ", "m0", 42, "t1");
  assert.ok("data" in r);
  assert.deepEqual(r.data, { conversation: { $link: "c" }, outbox: true, text: "hello", sent: 42, txnId: "t1", replyTo: { $link: "m0" } });
  assert.ok("problem" in outboxMessage("c", "   ", null, 1, "t"));
  assert.equal(textProblem("é".repeat(40_000)), "That's too long to send as one message.", "bytes, not characters");
});

test("reactions toggle the user's own and count it", () => {
  const rs = [{ emoji: "👍", count: 2, mine: false }, { emoji: "❤️", count: 1, mine: true }];
  assert.deepEqual(toggledReactions(rs, "👍"), [{ emoji: "👍", count: 3, mine: true }, rs[1]]);
  assert.deepEqual(toggledReactions(rs, "❤️"), [rs[0]], "the last one goes");
  assert.deepEqual(toggledReactions([], "🎉"), [{ emoji: "🎉", count: 1, mine: true }]);
  assert.equal(reactionOf("React 🎉"), "🎉");
  assert.equal(reactionOf("Reply"), null);
});

test("only the user's own sent messages can be edited or deleted", () => {
  const mine = message({ sender: { id: "@me", name: "You", me: true }, text: "hi" });
  const theirs = message({ sender: { id: "@ada", name: "Ada" }, text: "yo" });
  const all = { readOnly: false, textOnly: false };
  assert.ok(messageActions(mine, all).includes(EDIT) && messageActions(mine, all).includes(DELETE));
  assert.ok(!messageActions(theirs, all).includes(EDIT));
  assert.deepEqual(messageActions(message({ redacted: true }), all), []);
  for (const less of [{ readOnly: true, textOnly: false }, { readOnly: false, textOnly: true }]) {
    assert.deepEqual(messageActions(mine, less), [COPY]);
    assert.deepEqual(messageActions(message({}), less), []);
  }
  const edit = editPatch(mine, "hello");
  assert.ok("patch" in edit && edit.patch.pending === true);
  assert.ok("problem" in editPatch(theirs, "hello"));
  assert.deepEqual(deletePatch(), { redacted: true, pending: true, syncError: null });
});

test("message lines: quotes, typing, sending", () => {
  assert.equal(quoteText(message({ sender: { name: "Ada" }, text: "line one\nline two" })), "Ada: line one");
  assert.equal(quoteText(undefined), "A message that isn't loaded");
  assert.equal(typingText(["Ada Okafor"]), "Ada is typing…");
  assert.equal(typingText(["Ada Okafor", "Ben Hartley"]), "Ada and Ben are typing…");
  assert.equal(typingText(["a", "b", "c"]), "Several people are typing…");
  assert.equal(statusLine(message({ outbox: true })), "Sending…");
  assert.equal(statusLine(message({ outbox: true, sendError: "No network" })), "Not sent: No network");
  assert.equal(statusLine(message({ syncError: "Refused" })), "Refused");
  assert.equal(statusLine(message({})), "");
});

test("simple formatting becomes runs of text; anything more is left to the html node", () => {
  // simplehtml's tree for: Dinner is at <b>7</b>. Bring <i>dessert</i> and <a href=…>link</a> <code>c</code>
  const tree = {
    styles: [{ display: "Block" }, { font_weight: 700 }, { italic: true }, { color: [0, 0, 238, 255], underline: true }, { family: "Mono" }],
    nodes: [
      { role: "Document", style: 0, children: [1, 2, 4, 5, 7, 8, 10, 11] },
      { kind: { Text: "Dinner is at " }, role: "Text", style: 0 },
      { style: 1, children: [3] },
      { kind: { Text: "7" }, role: "Text", style: 1 },
      { kind: { Text: ". Bring " }, role: "Text", style: 0 },
      { style: 2, children: [6] },
      { kind: { Text: "dessert" }, role: "Text", style: 2 },
      { kind: { Text: " and " }, role: "Text", style: 0 },
      { role: "Link", style: 3, children: [9], link: 0 },
      { kind: { Text: "link" }, role: "Text", style: 3 },
      { kind: { Text: " " }, role: "Text", style: 0 },
      { role: "Code", style: 4, children: [12] },
      { kind: { Text: "c" }, role: "Text", style: 4 },
    ],
  };
  assert.deepEqual(formattedRuns(tree), [
    { text: "Dinner is at " },
    { text: "7", weight: "bold" },
    { text: ". Bring " },
    { text: "dessert", italic: true },
    { text: " and " },
    { text: "link", color: "$accent" },
    { text: " " },
    { text: "c", font: "monospace" },
  ]);
  const table = { styles: [{}], nodes: [{ role: "Document", style: 0, children: [1] }, { role: "Table", style: 0 }] };
  assert.equal(formattedRuns(table), null);
  assert.equal(formattedRuns(null), null);
});

test("people have their photo, or else their initials; a group has neither", () => {
  for (const [name, letters] of [["Ada Okafor", "AO"], ["ada", "A"], ["Mary Ann (Work) Lee", "ML"], ["Élodie Ünal", "ÉÜ"], ["+1 555 0142", ""], ["ada@example.com", ""], ["", ""]] as const) {
    assert.equal(initialsOf(name), letters, name);
  }
  const none = photosOf([]);
  assert.deepEqual(faceFor(ada, none), { photo: "", initials: "AO" });
  assert.equal(faceFor(club, none), null);
  const pictured = convo("p", { name: "Trail crew", kind: "group", members: [{ id: "+1", name: "Sam Reed", photo: { $blob: "abc" } }, { id: "+2", name: "+2" }] });
  assert.deepEqual(faceOf(pictured, "+1", "Sam", none), { photo: "abc", initials: "SR" });
  assert.deepEqual(faceOf(pictured, "+2", "", none), { photo: "", initials: "" });
  assert.deepEqual(faceOf(pictured, "+3", "Someone New", none), { photo: "", initials: "SN" });
});

test("someone without a photo of their own has their contact's", () => {
  const contact = (photo: string, emails: string[], phones: string[]) =>
    doc("Contact", { emails: emails.map((value) => ({ value })), phones: phones.map((value) => ({ value })), photo: { $blob: photo } });
  const photos = photosOf([
    contact("sam", ["Sam@Example.com"], ["(555) 555-0100"]),
    contact("priya", [], ["+351 912 345 678", "ask first", "12345"]),
    contact("lee", ["home@example.com"], ["020 7946 0100"]),
    contact("ana", ["home@example.com"], []),
  ]);
  assert.equal(photoAt(photos, "sam@example.com"), "sam");
  assert.equal(photoAt(photos, "+15555550100"), "sam", "without its country's code");
  assert.equal(photoAt(photos, "+351912345678"), "priya");
  assert.equal(photoAt(photos, "+1912345678"), "", "another country's");
  assert.equal(photoAt(photos, "+442079460100"), "lee", "with a 0 in front");
  assert.equal(photoAt(photos, "12345"), "priya");
  assert.equal(photoAt(photos, "+15550012345"), "", "only its end");
  assert.equal(photoAt(photos, "home@example.com"), "", "two people's");
  assert.equal(photoAt(photos, "@ada:x"), "");

  const c = convo("s", { kind: "direct", members: [{ id: "+15555550100", name: "Sam Reed" }] });
  assert.equal(faceFor(c, photos)?.photo, "sam");
  const own = convo("o", { kind: "direct", members: [{ id: "+15555550100", name: "Sam Reed", photo: { $blob: "mac" } }] });
  assert.equal(faceFor(own, photos)?.photo, "mac", "their own first");
});

test("each service with an account is asked by its own name, and people are told apart by it", () => {
  const of = (service: string, user: string) => accountOf(doc("ChatAccount", { service, user }));
  assert.deepEqual(kindsOf([of("imessage", "a"), of("dummy", "b"), of("imessage", "c")]), ["dummy", "imessage"]);
  assert.deepEqual(kindsOf([]), []);
  assert.equal(serviceName("imessage"), "chat-imessage");
  assert.notEqual(personKey("dummy", "ada"), personKey("imessage", "ada"));
});

test("several accounts are views of their own, told apart, and one failing is named", () => {
  const mac = accountOf(doc("ChatAccount", { service: "imessage", user: "a1b2", name: "Studio Mac" }, "mac"));
  const me = accountOf(doc("ChatAccount", { service: "matrix", user: "@me:x", name: "Me", error: "The server didn't answer." }, "me"));
  const onMac = convo("lena", { account: { $link: "mac" }, unread: 1 });
  const onMatrix = convo("room", { account: { $link: "me" } });
  assert.deepEqual(viewsOf([onMac, onMatrix], [mac]).map(viewKey), ["all", "direct"], "one needs no view");
  const views = viewsOf([onMac, onMatrix], [mac, me]);
  assert.deepEqual(views.slice(2), [
    { kind: "account", id: "me", name: "@me:x", state: "Can't sync" },
    { kind: "account", id: "mac", name: "Studio Mac", state: "" },
  ]);
  assert.deepEqual([onMac, onMatrix].filter((c) => inView(c, views[3]!)), [onMac]);
  assert.equal(unreadIn([onMac, onMatrix], views[2]!), 0);
  assert.equal(bannerText([mac, me]), "@me:x can't sync: The server didn't answer.");
});
