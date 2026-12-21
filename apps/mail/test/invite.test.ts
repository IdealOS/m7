/// <reference path="../../../sdk/src/temporal.d.ts" />
import assert from "node:assert/strict";
import { test } from "node:test";

import type { Doc } from "@idealos/sdk";
import { answerable, answerableUnsynced, eventFor, inviteEventOf, inviteOf, inviteSpan, inviteStatusText, inviteWhenText, replyEvent, replyPatch, type Invite } from "../src/invite.ts";

const LA = "America/Los_Angeles";
const sp = (s: string) => s.replace(/\s/g, " ");
const invite = (x: Record<string, unknown>): Invite => inviteOf({ method: "REQUEST", uid: "u1", title: "Design review", ...x })!;
const doc = (id: string, data: Record<string, unknown>): Doc => ({ id, type: "Event", created: 1, updated: 1, data });

test("invites are read defensively", () => {
  assert.equal(inviteOf(undefined), null);
  assert.equal(inviteOf({ uid: "u" }), null, "no start");
  const i = inviteOf({ uid: "u", start: "2026-12-11", method: "reply", attendee: { address: "rui@example.com", response: "accepted" }, organizer: { name: "Ana" } })!;
  assert.equal(i.method, "REPLY");
  assert.deepEqual(i.attendee, { address: "rui@example.com", response: "ACCEPTED" });
  assert.equal(i.organizer, null, "an organizer needs an address");
  assert.equal(invite({ start: "2026-12-11", location: "Faith Center\n1 Main St" }).location, "Faith Center, 1 Main St");
});

test("an invite's time is in its zone, shown in the device's", () => {
  // 9:30 in New York is 6:30 in Los Angeles.
  const i = invite({ start: "2026-12-11T09:30:00", end: "2026-12-11T10:00:00", timeZone: "America/New_York" });
  assert.deepEqual(inviteSpan(i, LA), { startMs: Date.parse("2026-12-11T14:30:00Z"), endMs: Date.parse("2026-12-11T15:00:00Z") });
  assert.equal(sp(inviteWhenText(i, LA, "en-US")), "Fri, Dec 11, 6:30 AM – 7:00 AM");
  // UTC, with a duration.
  const u = invite({ start: "2026-12-11T17:30:00Z", duration: "PT45M" });
  assert.equal(sp(inviteWhenText(u, LA, "en-US")), "Fri, Dec 11, 9:30 AM – 10:15 AM");
  // A zone Temporal doesn't know is taken as the device's.
  const w = invite({ start: "2026-12-11T09:30:00", timeZone: "Pacific Standard Time" });
  assert.equal(sp(inviteWhenText(w, LA, "en-US")), "Fri, Dec 11, 9:30 AM");
  // All day, one day and several.
  assert.equal(inviteWhenText(invite({ allDay: true, start: "2026-12-24", end: "2026-12-25" }), LA, "en-US"), "Thu, Dec 24, all day");
  assert.equal(inviteWhenText(invite({ allDay: true, start: "2026-12-24", end: "2026-12-27" }), LA, "en-US"), "Thu, Dec 24 – Sat, Dec 26");
  assert.equal(inviteWhenText(invite({ start: "soon" }), LA), "");
});

test("the synced event is found, and its answer read from the account's attendee", () => {
  const events = [
    doc("e2", { startMs: Date.parse("2026-12-18T17:30:00Z"), recurringEventId: "w", attendees: [{ email: "you@example.com", self: true, response: "accepted" }] }),
    doc("e1", { startMs: Date.parse("2026-12-11T17:30:00Z"), recurringEventId: "w", attendees: [{ email: "ana@example.com" }] }),
  ].map(inviteEventOf);
  assert.equal(events[0]!.response, "accepted");
  assert.equal(events[1]!.response, "");
  const i = invite({ start: "2026-12-11T17:30:00Z", repeats: true });
  assert.equal(eventFor(i, events, LA, Date.parse("2026-12-01"))?.id, "e1", "the next time");
  assert.equal(eventFor(i, events, LA, Date.parse("2026-12-15"))?.id, "e2");
  assert.equal(eventFor({ ...i, recurrenceId: "2026-12-18T17:30:00Z" }, events, LA, 0)?.id, "e2", "the time it names");
  assert.equal(eventFor(i, [], LA, 0), null);
  // An answer on its way shows as given.
  assert.equal(inviteEventOf(doc("x", { reply: "declined", pending: true, attendees: [{ self: true, response: "accepted" }] })).response, "declined");
});

test("answers: which invites, what the card says, and the change to the event", () => {
  const i = invite({ start: "2026-12-11T17:30:00Z" });
  const e = inviteEventOf(doc("e1", { startMs: 0, eventId: "g1" }));
  const status = (x: Invite, ev: typeof e | null) => inviteStatusText(x, ev, LA, Date.parse("2026-12-10"));
  assert.ok(answerable(i));
  assert.ok(!answerable({ ...i, method: "CANCEL" }));
  assert.ok(!answerable({ ...i, status: "CANCELLED" }));
  assert.equal(status(i, null), "You haven't answered.");
  assert.equal(status(i, e), "You haven't answered.");
  assert.equal(status(i, { ...e, response: "tentative", pending: true }), "You might go. Sending your answer…");
  assert.equal(status(i, { ...e, syncError: "no" }), "Your answer wasn't sent: no");
  assert.equal(status({ ...i, method: "CANCEL" }, e), "This event was cancelled.");
  assert.equal(status({ ...i, method: "REPLY", attendee: { name: "Rui", address: "r@x", response: "DECLINED" } }, null), "Rui isn't going.");

  assert.deepEqual(replyPatch(i, e, "accepted"), { reply: "accepted", replySeries: null, pending: true, syncError: null });
  // A repeating event's invitation answers every time of it.
  const series = { ...e, recurring: true };
  assert.equal(replyPatch({ ...i, repeats: true }, series, "declined").replySeries, true);
  assert.equal(replyPatch({ ...i, repeats: true, recurrenceId: "2026-12-11T17:30:00Z" }, series, "declined").replySeries, null);
});

test("an invite with no synced event is answered by making one, unless it's over", () => {
  const i = invite({ start: "2026-12-11T17:30:00Z", end: "2026-12-11T18:00:00Z" });
  const before = Date.parse("2026-12-10");
  const after = Date.parse("2026-12-12");
  assert.ok(answerableUnsynced(i, LA, before));
  assert.ok(!answerableUnsynced(i, LA, after));
  assert.ok(answerableUnsynced({ ...i, repeats: true }, LA, after), "it may have times to come");
  assert.ok(!answerableUnsynced({ ...i, method: "CANCEL" }, LA, before));
  assert.equal(inviteStatusText(i, null, LA, after), "This event isn't in your calendar.");

  assert.deepEqual(replyEvent(i, LA, "accepted"), {
    calendar: "primary", uid: "u1", title: "Design review", start: "2026-12-11T17:30:00Z", end: "2026-12-11T18:00:00Z",
    startMs: Date.parse("2026-12-11T17:30:00Z"), endMs: Date.parse("2026-12-11T18:00:00Z"), reply: "accepted", pending: true,
  });
  const day = replyEvent(invite({ allDay: true, start: "2026-12-24", end: "2026-12-25", repeats: true }), LA, "declined")!;
  assert.deepEqual([day.start, day.end, day.allDay, day.startMs, day.replySeries], ["2026-12-24", "2026-12-25", true, Date.parse("2026-12-24"), true]);
  assert.equal(replyEvent(invite({ start: "soon" }), LA, "accepted"), null);
  // Trying again, on the one made, still answers for every time.
  const made = inviteEventOf(doc("m", { startMs: 0, syncError: "no" }));
  assert.equal(replyPatch({ ...i, repeats: true }, made, "accepted").replySeries, true);
});
