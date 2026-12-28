// What the Chat section says, and what signing in takes.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { Doc } from "@idealos/sdk";
import { accountLine, canAdd, EMPTY_SIGN_IN, fieldsFor, listed, signInParams, unverified } from "../src/chat-text.ts";

const account = (data: Record<string, unknown>, id = "a"): Doc => ({ id, type: "ChatAccount", created: 0, updated: 0, data });

test("accounts are listed by user, a Mac's messages apart", () => {
  const docs = [account({ service: "matrix", user: "@zoe:x" }, "z"), account({ service: "imessage", user: "k" }, "m"), account({ service: "dummy", user: "@ann:x" }, "n")];
  assert.deepEqual(listed(docs).map((d) => d.id), ["n", "z"]);
});

test("an account's line says how it is", () => {
  const line = (data: Record<string, unknown>) => accountLine(account({ service: "dummy", user: "u", ...data }), 0);
  assert.equal(line({}), "Made-up friends · Signed in");
  assert.equal(line({ signedOut: true, error: "x" }), "Made-up friends · Signed out");
  assert.equal(line({ error: "No answer.", lastSync: 1 }), "Made-up friends · Can't sync: No answer.");
  assert.equal(line({ syncing: true }), "Made-up friends · Syncing…");
  assert.match(line({ lastSync: 1 }), /Synced /);
});

test("a server is asked for alone, and a password only when it takes nothing else", () => {
  assert.deepEqual(fieldsFor("server", false), ["server"]);
  assert.deepEqual(fieldsFor("server", true), ["server", "user", "password"]);
  assert.deepEqual(fieldsFor("user", false), ["user"]);
  assert.deepEqual(signInParams({ ...EMPTY_SIGN_IN, server: " matrix.org ", user: "x" }, ["server"]), { params: { server: "matrix.org" } });
  assert.deepEqual(signInParams({ server: "s", user: "u", password: " p " }, ["server", "user", "password"]), { params: { server: "s", user: "u", password: " p " } });
  assert.ok("problem" in signInParams(EMPTY_SIGN_IN, ["server"]));
});

test("accounts are added only to a running service that takes them here", () => {
  assert.equal(canAdd(undefined), false);
  assert.equal(canAdd({ service: "imessage", sign_in: "companion", accounts: [] }), false);
  assert.equal(canAdd({ service: "dummy", sign_in: "user", accounts: [] }), true);
});

test("only an account known not to be verified is asked to be", () => {
  const status = { service: "matrix", sign_in: "server", accounts: [{ account: "a", user: "u", state: "idle", verified: false }, { account: "b", user: "v", state: "idle" }] } as const;
  const of = (id: string) => unverified({ ...status, accounts: [...status.accounts] }, id);
  assert.deepEqual([of("a"), of("b"), of("c"), unverified(undefined, "a")], [true, false, false, false]);
});
