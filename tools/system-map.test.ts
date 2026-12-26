import assert from "node:assert/strict";
import { test } from "node:test";

import { type Crate, type Rules, manifest, members, page, problems } from "./system-map.ts";

test("a manifest's name, description and dependencies, tests' left out", () => {
  const toml = `[package]
name = "feedd"
description = "The \\"feeds\\" service."

[dependencies]
protocol.workspace = true
bus-client = { path = "../bus-client" }
serde = "1"
store = { package = "db", path = "../db" }

[dev-dependencies]
dbd = { path = "../dbd" }

[target.'cfg(target_os = "linux")'.dependencies]
sandbox.workspace = true

[build-dependencies.pdf]
path = "../pdf"
`;
  assert.deepEqual(manifest(toml), { name: "feedd", description: 'The "feeds" service.', deps: ["protocol", "bus-client", "serde", "db", "sandbox", "pdf"] });
});

test("the workspace's members, over several lines", () => {
  assert.deepEqual(members('[workspace]\nresolver = "2"\nmembers = ["crates/a", "crates/b",\n    "spikes/c"]\nexclude = ["x"]\n'), ["crates/a", "crates/b", "spikes/c"]);
});

const crate = (name: string, ...uses: string[]): Crate => ({ name, path: `crates/${name}`, description: `What ${name} owns.`, uses });
const rules = (exceptions: string[] = []): Rules => ({
  kinds: { protocol: "contract", db: "library", fetch: "library", dbd: "program", feedd: "program", maild: "program", osctl: "tool" },
  store: ["dbd"],
  exceptions,
});
const good = [crate("protocol"), crate("db", "protocol"), crate("fetch", "protocol"), crate("dbd", "db", "protocol"), crate("feedd", "fetch", "protocol"), crate("maild", "fetch"), crate("osctl", "dbd", "db")];

test("libraries below programs, programs apart, tools free", () => {
  assert.deepEqual(problems(good, rules()), []);
});

test("each rule that a dependency can break", () => {
  const swap = (name: string, ...uses: string[]) => good.map((c) => (c.name === name ? crate(name, ...uses) : c));
  assert.match(problems(swap("protocol", "db"), rules())[0], /^protocol -> db: a contract depends on no other crate/);
  assert.match(problems(swap("fetch", "dbd"), rules())[0], /^fetch -> dbd: a library can't depend on a program/);
  assert.match(problems(swap("feedd", "maild"), rules())[0], /^feedd -> maild: programs meet on the bus/);
  assert.match(problems(swap("feedd", "osctl"), rules())[0], /^feedd -> osctl: a program can't depend on a tool/);
  assert.match(problems(swap("feedd", "db"), rules())[0], /^feedd -> db: only the programs under "store"/);
});

test("a crate with no kind, a kind with no crate, and exceptions kept honest", () => {
  assert.match(problems([...good, crate("newd")], rules())[0], /^newd has no kind/);
  assert.match(problems(good.slice(0, -1), rules())[0], /^osctl is in tools\/system-map.json and isn't a crate/);
  const broken = good.map((c) => (c.name === "feedd" ? crate("feedd", "maild") : c));
  assert.deepEqual(problems(broken, rules(["feedd -> maild"])), []);
  assert.match(problems(good, rules(["feedd -> maild"]))[0], /^The exception "feedd -> maild" is no longer needed/);
});

test("the page lists each crate under its kind, with what it owns", () => {
  const text = page(good, rules(["feedd -> maild"]));
  assert.match(text, /## Programs\n\n\| crate \| owns \| depends on \|\n\|---\|---\|---\|\n\| \[`dbd`\]\(.*crates\/dbd\) \| What dbd owns\. \| `db`, `protocol` \|/);
  assert.match(text, /Only `dbd` link `db`/);
  assert.match(text, /Exceptions today:\n\n- `feedd -> maild`/);
});
