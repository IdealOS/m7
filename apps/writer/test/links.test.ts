import assert from "node:assert/strict";
import { test } from "node:test";
import { fromHtml, toHtml } from "../src/html.ts";
import { address, linkAt, linked, typedLook } from "../src/links.ts";
import { drawnLook, ownOf } from "../src/mirror.ts";
import { asData, edit, intern, para, type Paras, PLAIN, readWriting, textOf } from "../src/model.ts";

const site = "https://moxon.example/";
const to = (link: string) => intern({ link });
/** "See the site now", with "the site" a link. */
const doc: Paras = [para({ id: "a", runs: [{ text: "See ", look: PLAIN }, { text: "the site", look: to(site) }, { text: " now", look: PLAIN }] })];
const linksIn = (paras: Paras) => paras.flatMap((p) => p.runs.filter((r) => r.look.link).map((r) => [r.text, r.look.link]));

test("only web and mail addresses can be links, and their start may be left out", () => {
  const good: [string, string][] = [
    ["https://a.example/x?y#z", "https://a.example/x?y#z"], [" HTTP://a.example ", "HTTP://a.example"], ["www.a.example/x", "https://www.a.example/x"], ["a.example:8080", "https://a.example:8080"],
    ["jo@a.example", "mailto:jo@a.example"], ["mailto:jo@a.example?subject=Hi", "mailto:jo@a.example?subject=Hi"],
  ];
  for (const [typed, is] of good) assert.equal(address(typed), is);
  for (const bad of ["", "hello", "javascript:alert(1)", "data:text/html,x", "file:///etc/passwd", "https://", "https:///x", "a b.example", "mailto:", "https://a\u202e.example", "x".repeat(3000) + ".com", 7, null]) assert.equal(address(bad), null, String(bad));
});

test("a link is found from inside it and either end", () => {
  for (const at of [4, 8, 12]) assert.deepEqual(linkAt(doc, at), { from: 4, to: 12, link: site });
  assert.equal(linkAt(doc, 2), null);
  assert.equal(linkAt(doc, 14), null);
});

test("typing inside a link is part of it, and after it isn't", () => {
  assert.equal(typedLook(doc, 8, 0, to(site)).link, site);
  assert.equal(typedLook(doc, 12, 0, to(site)).link, undefined);
  assert.equal(typedLook(doc, 4, 8, to(site)).link, undefined, "typed over all of it");
  assert.equal(typedLook(doc, 6, 2, to(site)).link, site);
  const end: Paras = [para({ runs: [{ text: "x", look: to(site) }], end: to(site) })];
  assert.equal(typedLook(end, 1, 0, to(site)).link, undefined);
});

test("links are made, changed and removed", () => {
  assert.deepEqual(linksIn(linked(doc, 0, 3, "https://b.example")[0]), [["See", "https://b.example"], ["the site", site]]);
  assert.deepEqual(linksIn(linked(doc, 4, 12, undefined)[0]), []);
  const [made, end] = linked(doc, 0, 0, site, "Look\nhere", PLAIN);
  assert.deepEqual([textOf(made[0]!), end], ["Look hereSee the site now", 9]);
  assert.deepEqual(linksIn(made)[0], ["Look here", site]);
});

test("a link is drawn as one, and that isn't taken for the user's own look", () => {
  const drawn = drawnLook("body", to(site));
  assert.deepEqual([drawn.link, drawn.underline, drawn.color], [site, true, "#0b57d0"]);
  assert.equal(ownOf(drawn), to(site));
  assert.equal(drawnLook("body", intern({ link: site, color: "#ff0000" })).color, "#ff0000");
});

test("links are kept, but not one that a document shouldn't have", () => {
  const data = asData(doc);
  assert.deepEqual(linksIn(readWriting(data)), [["the site", site]]);
  const bad = JSON.parse(JSON.stringify(data).replace(site, "javascript:alert(1)"));
  assert.deepEqual(linksIn(readWriting(bad)), []);
});

test("links are copied and pasted, escaped, and unsafe ones only as text", () => {
  const amp = edit(doc, { at: 0, remove: 16, insert: "x" }, to(`${site}?a=1&b="2"`));
  assert.match(toHtml(amp), /<a href="https:\/\/moxon\.example\/\?a=1&amp;b=&quot;2&quot;">x<\/a>/);
  assert.deepEqual(linksIn(fromHtml(toHtml(doc)).paras), [["the site", site]]);
  const web = fromHtml(`<p>A <a class=x data-href="https://no.example" href='${site}' style="text-decoration:underline"><b>bold</b> one</a>, <a href="javascript:x">two</a>, <a href=/three>three</a></p>`).paras;
  assert.deepEqual(linksIn(web), [["bold", site], [" one", site]]);
  assert.equal(textOf(web[0]!), "A bold one, two, three");
  assert.ok(web[0]!.runs.every((r) => !r.look.underline));
});
