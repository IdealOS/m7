import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { overviewSvg, detailSvg } from "./arch-diagrams.ts";

const SESSION_CONF = new URL("../image/board/common/rootfs-overlay/etc/idealos/session.conf", import.meta.url);

for (const [name, svg] of [
  ["overview", overviewSvg()],
  ["detail", detailSvg("1 Jan 2026")],
] as const) {
  test(`${name}: is one well-formed SVG with no bad numbers`, () => {
    assert.match(svg, /^<svg [^>]*width="\d+" height="\d+"/);
    assert.equal(svg.trimEnd().endsWith("</svg>"), true);
    assert.equal(svg.split("<text ").length, svg.split("</text>").length);
    assert.doesNotMatch(svg, /NaN|undefined|Infinity/);
  });
}

const ARCHITECTURE_HTML = new URL("../docs/architecture.html", import.meta.url);

/** The daemons session starts on the device, by program name. */
function sessionServices(): string[] {
  const services = readFileSync(SESSION_CONF, "utf8")
    .split("\n")
    .map((l) => /dev-exec (\S+)/.exec(l)?.[1])
    .filter((s): s is string => s !== undefined);
  assert.ok(services.length >= 10, `only found ${services.length} services`);
  return services;
}

// The detailed map should keep up with the system: every daemon session starts
// on the device gets a box.
test("detail: shows every service session.conf starts", () => {
  const svg = detailSvg("1 Jan 2026");
  for (const s of sessionServices()) assert.match(svg, new RegExp(`>${s}<`), `no box for ${s}`);
});

// So should the interactive map: a node whose path names the crate, and since
// session runs it, not one still marked planned or future.
test("architecture.html: has a node, not a planned one, for every service session.conf starts", () => {
  const nodes = readFileSync(ARCHITECTURE_HTML, "utf8")
    .split("\n")
    .filter((l) => /^\s*\{ id: "[^"]+", .*layer: "[a-z]+", status: "/.test(l));
  for (const s of sessionServices()) {
    const node = nodes.find((l) => new RegExp(`sub: "[^"]*crates/${s}\\b`).test(l));
    assert.ok(node, `no node for ${s} (sub: "crates/${s}")`);
    assert.doesNotMatch(node, /status: "(planned|future)"/, `${s} runs, but its node says ${/status: "(\w+)"/.exec(node)?.[1]}`);
  }
});
