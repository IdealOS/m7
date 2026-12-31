import assert from "node:assert/strict";
import { test } from "node:test";

import { appEntries, matchActions, matchApps, moved, score, type AppEntry } from "../src/match.ts";

const apps: AppEntry[] = [
  "Mail",
  "Music",
  "Mahjong",
  "Calendar",
  "Cards",
  "Contacts",
  "Todo",
  "Synth Lab",
  "Shader Lab",
  "Settings",
  "Voice Lab",
  "Terminal",
].map((name) => ({ id: `org.moxon-os.${name.toLowerCase().replace(/ /g, "-")}`, name }));

const names = (typed: string) => matchApps(apps, typed).map((m) => m.app.name);

test("a name's start beats a word's start, which beats initials, which beat letters in order", () => {
  assert.equal(score("Mail", "mail"), 1000);
  const start = score("Synth Lab", "syn")!;
  const word = score("Synth Lab", "lab")!;
  const initials = score("Synth Lab", "sl")!;
  const letters = score("Synth Lab", "sth")!;
  assert.ok(start > word && word > initials && initials > letters, `${start} ${word} ${initials} ${letters}`);
  assert.equal(score("Todo", "x"), null);
  assert.equal(score("Todo", "  "), null);
});

test("apps match as they're typed, best first", () => {
  assert.deepEqual(names("m"), ["Mail", "Music", "Mahjong"]);
  assert.deepEqual(names("ma"), ["Mail", "Mahjong"]);
  assert.deepEqual(names("cal"), ["Calendar"]);
  assert.deepEqual(names("tdo"), ["Todo"]);
  assert.deepEqual(names("lab"), ["Synth Lab", "Voice Lab", "Shader Lab"]);
  assert.deepEqual(names("sl").slice(0, 2), ["Synth Lab", "Shader Lab"]);
  assert.deepEqual(names("MAIL"), ["Mail"]);
  assert.deepEqual(names("zz"), []);
  const many = Array.from({ length: 12 }, (_, i) => ({ id: `org.x.app${i}`, name: `App ${i}` }));
  assert.equal(matchApps(many, "app").length, 8, "at most eight");
});

test("the selection wraps around the results", () => {
  assert.equal(moved(0, 1, 3), 1);
  assert.equal(moved(2, 1, 3), 0);
  assert.equal(moved(0, -1, 3), 2);
  assert.equal(moved(5, 1, 0), 0);
});

test("app documents become entries, without the assistant", () => {
  const docs = [
    { data: { id: "org.moxon-os.mail", name: "Mail" } },
    { data: { id: "org.moxon-os.assistant", name: "Assistant" } },
    { data: { id: "org.x.nameless" } },
  ];
  assert.deepEqual(appEntries(docs, "org.moxon-os.assistant"), [{ id: "org.moxon-os.mail", name: "Mail" }]);
});

test("a window's actions are found by label, but for those it can't do now", () => {
  const a = (label: string, enabled = true) => ({ label, enabled });
  const all = [a("Move to Trash"), a("Archive"), a("Reply"), a("Reply All"), a("Redo", false)];
  assert.deepEqual(matchActions(all, "re").map((x) => x.label), ["Reply", "Reply All"]);
  assert.deepEqual(matchActions(all, "trash").map((x) => x.label), ["Move to Trash"]);
  assert.deepEqual(matchActions(all, ""), []);
  assert.equal(matchActions(all, "r", 1).length, 1);
});
