// Changing a keymap profile.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { KeymapAction, KeymapDescription, KeymapKeys } from "@idealos/sdk";
import {
  addKeys,
  changed,
  clashes,
  clashText,
  freeName,
  mergePatch,
  modifierChoices,
  nameProblem,
  originText,
  pointerChoices,
  pointerKey,
  pointerLabel,
  pointerNamed,
  profileFrom,
  putBack,
  removeKeys,
  rows,
  withMod,
  withPointer,
  type PointerKey,
  type PointerName,
  type Profile,
} from "../src/keymap.ts";

const keys = (context: string, ...chords: string[]): KeymapKeys[] =>
  chords.map((chord) => ({ chord, label: chord, context, from: context.startsWith("app:") ? "app" : "default" }));
const action = (id: string, label: string, kind: KeymapAction["kind"], defaults: KeymapKeys[], app?: string): KeymapAction => ({
  action: id,
  label,
  kind,
  ...(app ? { app } : {}),
  keys: defaults,
  defaults,
});
const undo = action("undo", "Undo", "edit", keys("global", "Mod+Z"));
const next = action("next-window", "Next Window", "window", keys("global", "Mod+Tab", "Alt+Tab"));
const close = action("close-window", "Close Window", "window", keys("global", "Mod+W"));
const refresh = action("refresh", "Refresh", "app", keys("global", "Mod+R"));
const reply = action("mail.reply", "Reply", "app", keys("app:mail", "Mod+R"), "mail");
const star = action("mail.star", "Star", "app", [], "mail");
const all: KeymapDescription = { mod_key: "command", sys_key: "ctrl", shipped: ["Default", "PC-style"], actions: [undo, next, close, refresh, reply, star] };
const empty: Profile = { mod_key: "command", sys_key: "ctrl", keys: {} };
const name = (id: string) => (id === "mail" ? "Mail" : id);

test("keys nothing has are added, and taken away again", () => {
  assert.deepEqual(clashes(all, undo, "Mod+U"), []);
  const added = addKeys(empty, all, undo, "Mod+U");
  assert.deepEqual(added.keys, { global: { "Mod+U": "undo" } });
  const now = { ...undo, keys: [...undo.keys, { chord: "Mod+U", label: "Mod+U", context: "global", from: "profile" as const }] };
  assert.deepEqual(removeKeys(added, all, now.keys[1]).keys, {}, "nothing's left of them");
  assert.deepEqual(removeKeys(empty, all, undo.keys[0]).keys, { global: { "Mod+Z": false } }, "usual ones are unbound");
  assert.deepEqual(addKeys(removeKeys(empty, all, undo.keys[0]), all, undo, "Mod+Z").keys, {}, "or as they were");
  assert.deepEqual(empty.keys, {}, "and the profile itself is never changed");
});

test("keys something has are taken from it, which is said first", () => {
  const found = clashes(all, undo, "Mod+R");
  assert.deepEqual(found.map((c) => c.action.action), ["refresh", "mail.reply"]);
  assert.equal(clashText(undo, found, name), "Mod+R is Refresh and Reply in Mail. Use it for Undo instead?");
  const before: Profile = { ...empty, keys: { "app:mail": { "Mod+R": "mail.star" } } };
  assert.deepEqual(addKeys(before, all, undo, "Mod+R").keys, { global: { "Mod+R": "undo" } }, "an app's own change gives way");
});

test("an app's keys go over the standard app ones, and the system lets go of its own", () => {
  assert.deepEqual(clashes(all, star, "Mod+R").map((c) => c.action.action), ["mail.reply"], "not Refresh");
  assert.deepEqual(addKeys(empty, all, star, "Mod+R").keys, { "app:mail": { "Mod+R": "mail.star" } });
  assert.deepEqual(clashes(all, star, "Mod+W").map((c) => c.action.action), ["close-window"]);
  assert.deepEqual(addKeys(empty, all, star, "Mod+W").keys, { global: { "Mod+W": false }, "app:mail": { "Mod+W": "mail.star" } });
  assert.equal(clashes(all, star, "Mod+Z").length, 1);
  assert.deepEqual(addKeys(empty, all, star, "Mod+Z").keys, { "app:mail": { "Mod+Z": "mail.star" } }, "Undo keeps its keys elsewhere");
});

test("an action's keys are put back as they came", () => {
  const profile: Profile = { ...empty, keys: { global: { "Mod+Z": "next-window", "Mod+U": "undo" } } };
  const now: KeymapDescription = {
    ...all,
    actions: [{ ...undo, keys: [{ chord: "Mod+U", label: "Mod+U", context: "global", from: "profile" }] }, { ...next, keys: [...next.keys, ...keys("global", "Mod+Z")] }, close, refresh, reply, star],
  };
  assert.deepEqual(putBack(profile, now, now.actions[0]).keys, {});
  // What's bound everywhere hides an app's usual keys, so they're said again.
  const hidden: Profile = { ...empty, keys: { global: { "Mod+R": "refresh" } } };
  assert.deepEqual(putBack(hidden, all, { ...reply, keys: [] }).keys["app:mail"], { "Mod+R": "mail.reply" });
});

test("where keys come from", () => {
  assert.equal(originText(undo), "Default");
  assert.equal(originText(reply), "From the app");
  assert.equal(originText(star), "");
  assert.equal(originText({ ...undo, keys: [] }), "Removed by you");
  assert.equal(originText({ ...undo, keys: keys("global", "Mod+U") }), "Changed by you");
  assert.equal(changed({ ...next, keys: [...next.keys].reverse() }), false, "in any order");
});

test("a change is saved as only what differs", () => {
  const from = { mod_key: "ctrl", keys: { global: { "Mod+K": "undo", "Mod+J": false }, text: { "Mod+L": "copy" } } };
  const to = { mod_key: "ctrl", sys_key: "command", keys: { global: { "Mod+J": false, "Mod+M": "redo" } } };
  assert.deepEqual(mergePatch(from, to), { sys_key: "command", keys: { global: { "Mod+K": null, "Mod+M": "redo" }, text: null } });
  assert.deepEqual(mergePatch(to, to), {});
});

test("a stored profile is read whatever is in it", () => {
  const value = { keys: { global: { "Mod+K": "undo", "Mod+J": false, "Mod+L": 3 }, text: "x" } };
  assert.deepEqual(profileFrom(value, all), { ...empty, keys: { global: { "Mod+K": "undo", "Mod+J": false } } });
  for (const bad of [undefined, null, "x", { keys: [] }]) assert.deepEqual(profileFrom(bad, all), empty);
});

test("changing a key keeps what a profile says of the pointer", () => {
  const value = { mod_key: "command", sys_key: "ctrl", keys: {}, pointer: { constrain: "Alt", duplicate: false } };
  const next = addKeys(profileFrom(value, all), all, undo, "Mod+U");
  assert.deepEqual(mergePatch(value, { ...next }), { keys: { global: { "Mod+U": "undo" } } });
});

test("the pointer's modifiers are the usual ones unless a profile says otherwise", () => {
  const read = (pointer?: Record<string, unknown>) => [pointerKey(pointer, "constrain"), pointerKey(pointer, "add-to-selection"), pointerKey(pointer, "duplicate")];
  assert.deepEqual(read(), ["Shift", "Shift", "Alt"]);
  assert.deepEqual(read({ constrain: "Alt", duplicate: false }), ["Alt", "Shift", false]);
  assert.deepEqual(read({ constrain: "sys", duplicate: "MOD" }), ["Sys", "Shift", "Mod"], "in any case, as the compositor reads them");
  assert.deepEqual(read({ constrain: "Ctrl", "add-to-selection": true, duplicate: null }), ["Shift", "Shift", "Alt"], "what can't be read is as if it weren't there");
});

test("a pointer modifier is set, turned off and put back", () => {
  const set = withPointer(empty, "duplicate", "Mod");
  assert.deepEqual(set, { ...empty, pointer: { duplicate: "Mod" } });
  assert.deepEqual(withPointer(set, "constrain", false).pointer, { duplicate: "Mod", constrain: false });
  assert.deepEqual(withPointer(set, "constrain", "Mod").pointer, { duplicate: "Mod", constrain: "Mod" }, "one may ask for several");
  assert.deepEqual(withPointer(set, "duplicate", "Alt"), empty, "the usual one is left out, and `pointer` with the last");
  assert.ok(!("pointer" in withPointer(empty, "duplicate", "Alt")));
  assert.deepEqual(set.pointer, { duplicate: "Mod" }, "and the profile itself is never changed");
  const other: Profile = { ...empty, pointer: { zoom: "Alt", constrain: "x", duplicate: false } };
  assert.deepEqual(withPointer(other, "duplicate", "Alt").pointer, { zoom: "Alt", constrain: "x" }, "the rest stays as it's stored");
});

test("a pointer modifier is saved as only what differs", () => {
  const value = { mod_key: "command", sys_key: "ctrl", keys: {}, pointer: { constrain: "Alt", zoom: "Sys" } };
  const saved = (from: Record<string, unknown>, name: PointerName, key: PointerKey) =>
    mergePatch(from, { ...withPointer(profileFrom(from, all), name, key) });
  assert.deepEqual(saved(value, "duplicate", false), { pointer: { duplicate: false } });
  assert.deepEqual(saved(value, "constrain", "Shift"), { pointer: { constrain: null } });
  assert.deepEqual(saved({ ...value, pointer: { constrain: "Alt" } }, "constrain", "Shift"), { pointer: null });
  assert.deepEqual(saved({ mod_key: "command", sys_key: "ctrl", keys: {} }, "constrain", "Sys"), { pointer: { constrain: "Sys" } });
});

test("the pointer's modifiers are shown as the keys that Mod and Sys are", () => {
  assert.deepEqual(pointerChoices(empty), ["Main (Command)", "System (Control)", "Option (Alt)", "Shift", "None"]);
  const pc = withMod(empty, "ctrl");
  assert.deepEqual(pointerChoices(pc), ["Main (Control)", "System (Command)", "Option (Alt)", "Shift", "None"]);
  assert.equal(pointerLabel("Alt", withMod(empty, "alt")), "Command (⌘, Super)", "Alt is the key that neither uses");
  for (const profile of [empty, pc, withMod(empty, "alt")]) {
    for (const key of ["Mod", "Sys", "Alt", "Shift", false] as const) assert.equal(pointerNamed(pointerLabel(key, profile), profile), key);
  }
  assert.equal(pointerNamed("Main (Control)", empty), undefined);
});

test("Mod and Sys always differ", () => {
  assert.deepEqual(withMod(empty, "ctrl"), { mod_key: "ctrl", sys_key: "command", keys: {} });
  assert.deepEqual(withMod(empty, "alt"), { mod_key: "alt", sys_key: "ctrl", keys: {} });
  assert.equal(modifierChoices("ctrl").length, 2);
});

test("actions are found by name, keys or app", () => {
  const shown = (search: string) => rows(all, search, name).map((r) => (r.kind === "heading" ? `# ${r.text}` : r.action.label));
  assert.deepEqual(shown(""), ["# Windows", "Next Window", "Close Window", "# Editing", "Undo", "# In Apps", "Refresh", "# Mail", "Reply", "Star"]);
  assert.deepEqual(shown("mail re"), ["# Mail", "Reply"]);
  assert.deepEqual(shown("mod+w"), ["# Windows", "Close Window"]);
  assert.deepEqual(shown("nothing"), []);
  assert.deepEqual(rows(null, "", name), []);
});

test("profiles have names of their own", () => {
  assert.equal(freeName("My Keys", ["Default"]), "My Keys");
  assert.equal(freeName("My Keys", ["My Keys", "My Keys 2"]), "My Keys 3");
  assert.equal(nameProblem("Work", ["Default"]), null);
  for (const bad of ["", "Default", "x".repeat(41)]) assert.ok(nameProblem(bad, ["Default"]));
});
