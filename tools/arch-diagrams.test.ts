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

// The detailed map should keep up with the system: every daemon session starts
// on the device gets a box.
test("detail: shows every service session.conf starts", () => {
  const svg = detailSvg("1 Jan 2026");
  const services = readFileSync(SESSION_CONF, "utf8")
    .split("\n")
    .map((l) => /dev-exec (\S+)/.exec(l)?.[1])
    .filter((s): s is string => s !== undefined);
  assert.ok(services.length >= 10, `only found ${services.length} services`);
  for (const s of services) assert.match(svg, new RegExp(`>${s}<`), `no box for ${s}`);
});
