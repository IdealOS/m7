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
  monthsBefore,
  sizeText,
  storedLine,
} from "../src/mail.ts";

const JAN_1_2026 = Date.UTC(2026, 0, 1);

test("the account's backfill says what's kept", () => {
  assert.deepEqual(keepFrom(undefined), { kind: "all" }, "an account from before backfill was kept");
  assert.deepEqual(keepFrom({ before: 5 }), { kind: "all" });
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
});

test("each choice makes its backfill call", () => {
  const now = Date.UTC(2026, 11, 9, 4, 30);
  assert.deepEqual(choiceParams(ALL_MAIL, now), { on: true });
  assert.deepEqual(choiceParams(RECENT_ONLY, now), { on: false });
  assert.equal(choiceParams(CHOOSE_DATE, now), "date");
  assert.deepEqual(choiceParams("Last year", now), { on: true, since: Date.UTC(2025, 11, 9) });
  assert.deepEqual(choiceParams("Last 6 months", now), { on: true, since: Date.UTC(2026, 5, 9) });
  assert.equal(choiceParams(`Since ${dayText(JAN_1_2026)}`, now), null, "what's kept already");
});

test("months back land on midnight UTC, the 31st on a short month's last day", () => {
  assert.equal(monthsBefore(Date.UTC(2026, 2, 31, 23), 1), Date.UTC(2026, 1, 28));
  assert.equal(monthsBefore(Date.UTC(2026, 0, 15), 24), Date.UTC(2024, 0, 15));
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
