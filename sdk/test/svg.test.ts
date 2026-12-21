import assert from "node:assert/strict";
import { afterEach, test } from "node:test";

import { importSvg, parsePath, pathBox, type SvgNode } from "../src/svg.ts";

const PNG = "iVBORw0KGgo=";
const stored: string[] = [];
(globalThis as { __idealos?: unknown }).__idealos = {
  storeBlob: async (data: string) => {
    if (data === "AAAA") throw new Error("full");
    stored.push(data);
    return `hash${stored.length}`;
  },
};
afterEach(() => void (stored.length = 0));

const draw = (inside: string, attrs = 'viewBox="0 0 100 50"') => importSvg(`<svg xmlns="http://www.w3.org/2000/svg" ${attrs}>${inside}</svg>`);
const only = async (inside: string, attrs?: string): Promise<SvgNode> => {
  const d = await draw(inside, attrs);
  assert.deepEqual(d.unsupported, []);
  assert.equal(d.nodes.length, 1, JSON.stringify(d.nodes));
  return d.nodes[0]!;
};
const box = (d: string) => {
  const b = pathBox(parsePath(d))!;
  return [b.x, b.y, b.w, b.h].map((v) => Math.round(v * 100) / 100);
};

test("each kind of shape comes out as a path where it was", async () => {
  assert.deepEqual(await only('<rect x="10" y="5" width="20" height="10" fill="red"/>'), {
    kind: "path",
    props: { x: 10, y: 5, d: "M0 0L20 0L20 10L0 10Z", fill: "#ff0000" },
  });
  const at = async (s: string) => {
    const { props } = (await only(s)) as { props: { x: number; y: number; d: string } };
    return [props.x, props.y, ...box(props.d).slice(2)];
  };
  assert.deepEqual(await at('<circle cx="20" cy="20" r="10"/>'), [10, 10, 20, 20]);
  assert.deepEqual(await at('<ellipse cx="20" cy="20" rx="10" ry="5"/>'), [10, 15, 20, 10]);
  assert.deepEqual(await at('<polygon points="0,0 10,0 5 8"/>'), [0, 0, 10, 8]);
  assert.deepEqual(await at('<line x1="1" y1="2" x2="5" y2="2" stroke="blue"/>'), [1, 2, 4, 0]);
  assert.deepEqual(await at('<rect width="50%" height="50%" rx="4"/>'), [0, 0, 50, 25]);
});

test("path data: every command, relative, run together and smooth", () => {
  assert.deepEqual(box("M10 10h20v5H10z"), [10, 10, 20, 5]);
  assert.deepEqual(box("m1 1 2 2 3-3"), [1, 0, 5, 3]);
  assert.deepEqual(box("M0 0C0 10 10 10 10 0S20-10 20 0"), [0, -7.5, 20, 15]);
  assert.deepEqual(box("M0 0Q5 10 10 0T20 0"), [0, -5, 20, 10]);
  // Arc flags need no spaces.
  assert.deepEqual(box("M0 0a5 5 0 1110 0"), [0, -5, 10, 5]);
  // Up to the first mistake.
  assert.deepEqual(box("M0 0L5 5L9"), [0, 0, 5, 5]);
  assert.equal(pathBox(parsePath("L5 5")), null);
  // A line after a close starts from where the shape did.
  assert.deepEqual(parsePath("M1 1L5 5ZL9 9").slice(3), [{ to: "M", p: [1, 1] }, { to: "L", p: [9, 9] }]);
});

test("transforms are worked in, a group's and the view box's too", async () => {
  const n = await only('<g transform="translate(10 0) scale(2)"><rect x="1" y="1" width="4" height="4" transform="rotate(90)" stroke="#000" fill="none"/></g>', 'viewBox="0 0 50 25" width="100"');
  assert.deepEqual(n.props, { x: 0, y: 4, d: "M16 0L16 16L0 16L0 0Z", fill: "none", stroke: "#000000", stroke_width: 4 });
});

test("styles: attributes, then the sheet by weight, then the style attribute; some are inherited", async () => {
  const d = await draw(`<style>.a { fill: lime } rect { fill: red; stroke-width: 3 } #c{fill:rgb(1 2 3 / 50%)}</style>
    <g fill="blue"><rect class="a" width="1" height="1"/><circle r="1"/><rect id="c" class="a" width="1" height="1"/>
    <rect style="fill: hsl(240, 100%, 50%)" width="1" height="1"/></g>`);
  assert.deepEqual(d.nodes.map((n) => (n.props as { fill: string }).fill), ["#00ff00", "#0000ff", "#01020380", "#0000ff"]);
});

test("a gradient is laid out over the shape's box as CSS measures it", async () => {
  const g = (attrs: string, kind = "linear") => `<${kind}Gradient id="g" ${attrs}><stop stop-color="red"/><stop offset="1" stop-color="blue"/></${kind}Gradient>`;
  const fill = async (def: string, shape: string) => ((await only(`<defs>${def}</defs>${shape}`)) as { props: { fill: string } }).props.fill;
  const rect = '<rect x="10" y="10" width="40" height="20" fill="url(#g)"/>';
  assert.equal(await fill(g(""), rect), "linear-gradient(90deg, #ff0000 0px, #0000ff 40px)");
  assert.equal(await fill(g('gradientUnits="userSpaceOnUse" x1="20" x2="30"'), rect), "linear-gradient(90deg, #ff0000 10px, #0000ff 20px)");
  assert.equal(await fill(g('x2="0" y2="1" spreadMethod="repeat"'), rect), "repeating-linear-gradient(180deg, #ff0000 0px, #0000ff 20px)");
  assert.equal(await fill(g("", "radial"), rect), "radial-gradient(20px 10px at 20px 10px, #ff0000 0%, #0000ff 100%)");
  // Corner to corner of a wide box, lines of one colour run along the other diagonal.
  assert.equal(await fill(g('y2="1"'), rect), "linear-gradient(153.435deg, #ff0000 0px, #0000ff 35.777px)");
  assert.equal(await fill(g("").replace('id="g"', 'id="h"') + '<linearGradient id="g" xlink:href="#h" x1="1" x2="0"/>', rect), "linear-gradient(-90deg, #ff0000 0px, #0000ff 40px)");
});

test("a gradient that fades keeps its colour, as SVG mixes it", async () => {
  const n = await only('<linearGradient id="g"><stop stop-color="white"/><stop offset="1" stop-color="yellow" stop-opacity="0"/></linearGradient><rect width="40" height="4" fill="url(#g)"/>');
  assert.equal((n.props as { fill: string }).fill, "linear-gradient(90deg, #ffffff 0px, #ffffbfbf 10px, #ffff8080 20px, #ffff4040 30px, #ffff0000 40px)");
});

test("fading, clips, masks and blends make groups", async () => {
  const faded = await only('<g opacity=".5"><rect width="9" height="9"/><rect width="5" height="5"/></g>');
  assert.equal(faded.kind, "group");
  assert.deepEqual(faded.props, { x: 0, y: 0, w: 100, h: 50, opacity: 0.5 });
  // One paint needs no group to fade.
  assert.deepEqual((await only('<rect opacity=".5" width="9" height="9"/>')).props, { x: 0, y: 0, d: "M0 0L9 0L9 9L0 9Z", fill: "#00000080" });
  const clip = await only('<clipPath id="c" clipPathUnits="objectBoundingBox"><rect width=".5" height="1"/></clipPath><rect x="10" width="20" height="10" clip-path="url(#c)"/>');
  assert.equal((clip.props as { clip_path: string }).clip_path, "M10 0L20 0L20 10L10 10Z");
  const mask = (await only('<mask id="m"><circle r="9" fill="white"/></mask><rect width="9" height="9" mask="url(#m)" style="mix-blend-mode: multiply"/>')) as Extract<SvgNode, { kind: "group" }>;
  assert.deepEqual([mask.props.mask, mask.props.blend, mask.children.length, mask.children[0]!.kind], ["luminance", "multiply", 2, "group"]);
});

test("text stands on its line, in runs, and turned in a group", async () => {
  const t = await only('<text x="10" y="40" font-size="20" fill="navy">Hello <tspan font-weight="bold">there</tspan></text>');
  assert.deepEqual(t.props, { x: 10, y: 19.72, h: 26, runs: [{ text: "Hello ", size: 20, color: "#000080" }, { text: "there", size: 20, color: "#000080", weight: 700 }] });
  const mid = (await only('<text x="50" y="20" text-anchor="middle" font-family="\'Space Mono\', monospace">Hi</text>')).props as { x: number; w: number; align: string; runs: { font: string }[] };
  assert.deepEqual([mid.x + mid.w / 2, mid.align, mid.runs[0]!.font], [50, "center", "Space Mono"]);
  const turned = (await only('<text transform="translate(30 30) rotate(-45)">Up</text>')) as Extract<SvgNode, { kind: "group" }>;
  assert.deepEqual([turned.props.x, turned.props.y, turned.props.rotate, turned.children[0]!.kind], [30, 30, -45, "label"]);
  const rows = await draw('<text><tspan x="0" y="10">One</tspan>\n<tspan x="0" dy="12">Two</tspan></text>');
  assert.deepEqual(rows.nodes.map((n) => (n.props as { runs: { text: string }[] }).runs[0]!.text), ["One", "Two"]);
});

test("use draws again, never itself", async () => {
  const d = await draw('<defs><rect id="r" width="5" height="5"/><g id="loop"><use href="#loop"/></g></defs><use xlink:href="#r" x="10" fill="red"/><use href="#loop"/>');
  assert.deepEqual(d.nodes.map((n) => (n.props as { x: number }).x), [10]);
  // A billion of them stops.
  const bomb = Array.from({ length: 12 }, (_, i) => `<g id="a${i + 1}">${`<use href="#a${i}"/>`.repeat(10)}</g>`).join("");
  await assert.rejects(draw(`<defs><rect id="a0" width="1" height="1"/>${bomb}</defs><use href="#a12"/>`), /more than/);
});

test("embedded pictures are stored once and shown", async () => {
  const i = `<image x="10" width="20" height="10" href="data:image/png;base64,${PNG}"/>`;
  const d = await draw(i + i);
  assert.deepEqual(stored, [PNG]);
  assert.deepEqual(d.nodes[1], { kind: "image", props: { x: 10, y: 0, w: 20, h: 10, fit: "contain", blob: "hash1" } });
  const none = await draw('<image width="1" height="1" href="data:image/png;base64,AAAA"/><image width="1" height="1" href="http://example.com/a.png"/>');
  assert.deepEqual([none.nodes, none.unsupported.map((u) => u.what).sort()], [[], ["a picture in another file", "an embedded picture that couldn't be stored"]]);
});

test("what it can't show is said, most first", async () => {
  const d = await draw('<foreignObject/><script/><rect width="5" height="5" filter="url(#f)"/><rect width="5" height="5" filter="url(#f)"/><text><textPath href="#p">x</textPath></text>');
  assert.equal(d.nodes.length, 2);
  assert.deepEqual(d.unsupported[0], { what: "a filter effect", count: 2 });
  assert.deepEqual(d.unsupported.slice(1).map((u) => u.what).sort(), ["a script", "embedded HTML", "text along a path"]);
});

test("a file that isn't SVG is refused", async () => {
  for (const s of ["", "hello", "<html></html>", "<svg><g></svg>", "<svg", "<svg><!-- "]) await assert.rejects(importSvg(s), /not an SVG file/, s);
  const d = await importSvg('<?xml version="1.0"?><!DOCTYPE svg [<!ENTITY a "b">]><svg:svg xmlns:svg="x" width="1in" height="48"><svg:title>A &amp; B</svg:title></svg:svg>');
  assert.deepEqual([d.title, d.width, d.height, d.nodes], ["A & B", 96, 48, []]);
});
