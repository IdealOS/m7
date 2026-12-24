// The Printers section's wording.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { PrinterDetails, PrinterInfo, PrintJob } from "@idealos/sdk";

import { aboutLine, jobsShown, missingLine, stateLine, summary } from "../src/printers-text.ts";

const printer = (over: Partial<PrinterInfo> = {}): PrinterInfo => ({ id: "a", name: "Laser", uri: "ipp://a/", usable: true, default: false, ...over });
const details = (over: Partial<PrinterDetails> = {}): PrinterDetails => ({
  id: "a",
  name: "Laser",
  color: false,
  sides: ["one"],
  copies: 99,
  paper: [],
  loaded: [],
  stopped: false,
  problems: [],
  ...over,
});

test("what was found, in words", () => {
  assert.equal(summary(null, true), "Looking for printers…");
  assert.equal(summary({ printers: [] }, false), "No printers found on this network.");
  assert.equal(summary({ printers: [printer()] }, false, "en-US"), "1 printer found.");
  assert.equal(summary({ printers: [printer(), printer({ id: "b" })] }, false, "en-US"), "2 printers found.");
  assert.equal(missingLine({ printers: [], missingDefault: { id: "b", name: "Den" } }), "The default printer, Den, isn't on this network now, or is switched off.");
  assert.equal(missingLine({ printers: [] }), "");
});

test("what a printer is", () => {
  assert.equal(aboutLine(printer({ model: "Brother HL", place: "Office", color: false, duplex: true })), "Brother HL · Office · Black and white · Two-sided");
  assert.equal(aboutLine(printer({ model: "Laser" })), "", "not its name twice, nor what it doesn't say");
});

test("how a printer is", () => {
  const says = (c?: PrinterDetails | "unreachable") => stateLine(printer(), c);
  assert.deepEqual(says(), { text: "Checking…", bad: false });
  assert.deepEqual(says("unreachable"), { text: "It isn't answering. Is it switched on?", bad: true });
  assert.deepEqual(says(details()), { text: "Ready", bad: false });
  assert.deepEqual(says(details({ problems: ["toner or ink is low"] })), { text: "Toner or ink is low", bad: false });
  assert.deepEqual(says(details({ stopped: true, problems: ["out of paper"] })), { text: "Stopped: out of paper", bad: true });
  assert.match(stateLine(printer({ usable: false }), undefined).text, /can't be used/);
});

test("jobs going on, and the last failures", () => {
  const job = (id: number, state: PrintJob["state"]) => ({ id, state }) as PrintJob;
  const jobs = [job(1, "failed"), job(2, "failed"), job(3, "done"), job(4, "failed"), job(5, "failed"), job(6, "waiting"), job(7, "cancelled")];
  assert.deepEqual(jobsShown(jobs).map((j) => j.id), [2, 4, 5, 6]);
});
