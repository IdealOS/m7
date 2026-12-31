// The Mail section: how far back mail is kept, and the call each choice makes.

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  ALL_MAIL,
  CHOOSE_DATE,
  RECENT_ONLY,
  choiceParams,
  dayFromIso,
  dayText,
  dayIso,
  keepFrom,
  keepLabel,
  keepOptions,
  LINK_APPS,
  linkAppFrom,
  linkValue,
  sendersFrom,
  signInLabel,
  signInProblem,
  sizeText,
  storedLine,
} from "../src/mail.ts";

const JAN_1_2026 = Date.UTC(2026, 0, 1);

test("the account's backfill says what's kept, the last year unless it says otherwise", () => {
  assert.deepEqual(keepFrom(undefined), { kind: "days", days: 365 }, "maild's default");
  assert.deepEqual(keepFrom({ before: 5 }), { kind: "days", days: 365 });
  assert.deepEqual(keepFrom({ all: true }), { kind: "all" });
  assert.deepEqual(keepFrom({ keepDays: 730 }), { kind: "days", days: 730 });
  assert.deepEqual(keepFrom({ since: JAN_1_2026, done: true }), { kind: "since", since: JAN_1_2026 });
  assert.deepEqual(keepFrom({ off: true, since: JAN_1_2026 }), { kind: "recent" }, "off wins");
});

test("what's kept is named, and a day kept is offered first after All mail", () => {
  assert.equal(keepLabel({ kind: "all" }), ALL_MAIL);
  assert.equal(keepLabel({ kind: "recent" }), RECENT_ONLY);
  assert.equal(keepLabel({ kind: "since", since: JAN_1_2026 }), `Since ${dayText(JAN_1_2026)}`);
  const opts = keepOptions({ kind: "since", since: JAN_1_2026 });
  assert.deepEqual(opts.slice(0, 2), [ALL_MAIL, `Since ${dayText(JAN_1_2026)}`]);
  assert.equal(opts.at(-1), CHOOSE_DATE);
  assert.ok(!keepOptions({ kind: "all" }).some((o) => o.startsWith("Since")));
  assert.equal(keepLabel({ kind: "days", days: 365 }), "Last year");
  assert.equal(keepLabel({ kind: "days", days: 90 }), "Last 90 days");
  assert.deepEqual(keepOptions({ kind: "days", days: 365 }).slice(0, 2), [ALL_MAIL, "Last 6 months"]);
  assert.deepEqual(keepOptions({ kind: "days", days: 90 }).slice(0, 2), [ALL_MAIL, "Last 90 days"]);
});

test("each choice makes its backfill call; the presets are windows that move", () => {
  assert.deepEqual(choiceParams(ALL_MAIL), { on: true });
  assert.deepEqual(choiceParams(RECENT_ONLY), { on: false });
  assert.equal(choiceParams(CHOOSE_DATE), "date");
  assert.deepEqual(choiceParams("Last year"), { on: true, days: 365 });
  assert.deepEqual(choiceParams("Last 6 months"), { on: true, days: 183 });
  assert.equal(choiceParams(`Since ${dayText(JAN_1_2026)}`), null, "what's kept already");
});

test("ISO days read as midnight UTC, as osctl reads --since", () => {
  assert.equal(dayFromIso("2026-01-01"), JAN_1_2026);
  assert.equal(dayFromIso("2024-01-01"), 1_704_067_200_000);
  assert.equal(dayFromIso("2026-02-30"), null);
  assert.equal(dayFromIso("2026-1-01"), null);
  assert.equal(dayIso(dayFromIso("2028-02-29") ?? 0), "2028-02-29");
  assert.equal(dayFromIso("2026-02-30"), null);
  assert.equal(dayFromIso("Jan 1"), null);
  assert.equal(dayIso(JAN_1_2026 + 5_000), "2026-01-01");
});

test("the stored line counts the mail and says how far back it goes", () => {
  assert.equal(storedLine(undefined), "");
  assert.equal(storedLine({}), "");
  const data = { stored: { emails: 12_345, bytes: 184_000_000 }, backfill: { before: JAN_1_2026, done: true } };
  assert.equal(storedLine(data), `12,345 emails · 184 MB · back to ${dayText(JAN_1_2026)}`);
  const going = { stored: { emails: 1, bytes: 2_400_000 }, backfill: { before: JAN_1_2026 } };
  assert.equal(storedLine(going), `1 email · 2.4 MB · back to ${dayText(JAN_1_2026)}, getting older mail…`);
});

test("sizes are brief", () => {
  assert.equal(sizeText(84_000), "84 KB");
  assert.equal(sizeText(2_400_000), "2.4 MB");
  assert.equal(sizeText(184_000_000), "184 MB");
  assert.equal(sizeText(1_300_000_000), "1.3 GB");
  assert.equal(sizeText(1_300_000_000, "de-DE"), "1,3 GB");
});

test("signing in: the button's label, and what a failed sign-in says", () => {
  assert.equal(signInLabel(false, false), "Sign in to Gmail");
  assert.equal(signInLabel(false, true), "Sign in again");
  assert.equal(signInLabel(true, false), "Start over");
  assert.equal(signInProblem("abandoned", "another sign-in started"), "", "the newer one tells");
  assert.equal(signInProblem("abandoned", "no answer from Google's sign-in in time"), "Nobody signed in within 10 minutes. Try again.");
  assert.equal(signInProblem("rejected", "Google said no: access_denied"), "Google didn't sign you in: Google said no: access_denied");
  assert.match(signInProblem("no_client", "x"), /osctl mail login/);
  assert.equal(signInProblem("timeout", "slow"), "Couldn't sign in: slow");
});

test("links open in Web unless Web Lite was chosen, and each choice is read back as itself", () => {
  assert.equal(linkAppFrom(undefined), "Web");
  assert.equal(linkAppFrom("something else"), "Web");
  for (const app of LINK_APPS) assert.equal(linkAppFrom(linkValue(app)), app);
});

test("the senders whose pictures show are listed in order, each once", () => {
  assert.deepEqual(sendersFrom(["b@x.example", "a@x.example", 4, "", "b@x.example"]), ["a@x.example", "b@x.example"]);
  assert.deepEqual(sendersFrom(null), []);
});
