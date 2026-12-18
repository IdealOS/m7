// The Servers section's wording and form checks.

import assert from "node:assert/strict";
import { test } from "node:test";

import { address, codeOf, EMPTY_FORM, formProblem, portOf, problemText } from "../src/servers-text.ts";

test("the new-server form needs a host and a user, and a port if given must be one", () => {
  const f = { ...EMPTY_FORM, host: "box.local", user: "josh" };
  assert.equal(formProblem(f), "");
  assert.equal(formProblem({ ...f, port: "2222" }), "");
  assert.match(formProblem({ ...f, host: " " }), /server's name/);
  assert.match(formProblem({ ...f, host: "-oProxyCommand=x" }), /isn't a server/);
  assert.match(formProblem({ ...f, host: "box local" }), /isn't a server/);
  assert.match(formProblem({ ...f, user: "" }), /user/);
  assert.match(formProblem({ ...f, port: "0" }), /port/);
  assert.match(formProblem({ ...f, port: "70000" }), /port/);
  assert.match(formProblem({ ...f, port: "22a" }), /port/);
});

test("ports, addresses and problems read plainly", () => {
  assert.equal(portOf(""), undefined);
  assert.equal(portOf(" 2222 "), 2222);
  assert.equal(address({ user: "josh", host: "box", port: 22 }), "josh@box");
  assert.equal(address({ user: "josh", host: "box", port: 2222 }), "josh@box:2222");
  assert.match(problemText("auth_failed", "x"), /authorized_keys/);
  assert.match(problemText("host_key_changed", "x"), /changed/);
  assert.equal(problemText("unreachable", "no route"), "Couldn't reach the server: no route");
  assert.equal(problemText("odd", "as is"), "as is");
  assert.deepEqual(codeOf(Object.assign(new Error("gone"), { code: "unreachable" })), { code: "unreachable", message: "gone" });
  assert.deepEqual(codeOf("plain"), { code: "", message: "plain" });
});
