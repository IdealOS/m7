import assert from "node:assert/strict";
import { test } from "node:test";

import type { ImportedLogins } from "@idealos/sdk";
import { exportName, leftOutText, planLines, resultText } from "../src/importing.ts";

const none: ImportedLogins = { added: 0, updated: 0, same: 0, older: [], unsure: [], refused: [] };

test("a plan has a line for each kind of login", () => {
  assert.deepEqual(planLines(none, false), ["There are no passwords in this file."]);
  assert.deepEqual(planLines({ ...none, added: 1, same: 2, older: ["x"] }, false), ["1 password to add.", "3 passwords here already, 1 of them changed here since."]);
  const unsure = { ...none, unsure: ["a", "b", "c", "d"] };
  assert.match(planLines(unsure, false)[0]!, /a, b, c and 1 more\. Yours will stay\./);
  assert.match(planLines(unsure, true)[0]!, /The file's will replace yours\./);
  const all = { added: 1, updated: 1, same: 1, older: ["x"], unsure: ["y"], refused: [{ title: "z", why: "too long" }] };
  assert.equal(planLines(all, false).length, 5, "the window has room for five");
});

test("what's left out and what was done are said", () => {
  const e = { from: "Bitwarden", logins: [], noPassword: 1, notLogins: 2 };
  assert.equal(leftOutText(e), "Left out: 1 login with no password (a passkey, perhaps), and 2 items that aren't logins.");
  assert.equal(leftOutText({ ...e, noPassword: 0, notLogins: 0 }), "");
  assert.equal(resultText({ ...none, added: 3 }), "3 passwords added.");
  assert.equal(resultText({ ...none, updated: 2, refused: [{ title: "z", why: "" }] }), "0 passwords added, 2 updated, 1 couldn't be imported.");
});

test("an export is named by when it was made", () => {
  assert.equal(exportName(new Date(2026, 0, 2, 3, 4, 5)), "IdealOS Passwords 2026-01-02 030405.csv");
});
