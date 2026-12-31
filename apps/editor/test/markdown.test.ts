// The preview's Markdown: blocks, inline marks as HTML, and the page it makes.

import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { test } from "node:test";

import { blobImages, blobRefs, htmlToMarkdown, imageLine, inlineHtml, parse, placedHref, saysTitle, toHtml } from "../src/markdown.ts";
import { docTarget, followIn, isWebAddress } from "../src/links.ts";

const ID = "01a21a7a-007e-74b5-9e52-44e947d4b90a";
const HASH = "a".repeat(64);

test("inline marks become HTML", () => {
  assert.equal(inlineHtml("some **bold**, _soft_ and `code`"), "some <strong>bold</strong>, <em>soft</em> and <code>code</code>");
  assert.equal(
    inlineHtml(`see [the *plan*](doc:${ID}) or [web](https://x.org)`),
    `see <a href="doc:${ID}">the <em>plan</em></a> or <a href="https://x.org">web</a>`,
  );
  assert.equal(inlineHtml(`![a cat](blob:${HASH})`), `<img src="blob:${HASH}" alt="a cat">`);
  // Marks inside code stay as written; words with underscores aren't emphasis.
  assert.equal(inlineHtml("`a **b**` and snake_case_name"), "<code>a **b**</code> and snake_case_name");
});

test("what a note says is never HTML", () => {
  assert.equal(inlineHtml(`<script>x()</script> & "q"`), "&lt;script&gt;x()&lt;/script&gt; &amp; &quot;q&quot;");
  assert.equal(inlineHtml(`[x](a"onclick="y)`), `<a href="a&quot;onclick=&quot;y">x</a>`);
  assert.equal(inlineHtml("`<b>`"), "<code>&lt;b&gt;</code>");
  assert.ok(!toHtml("```\n</pre><script>\n```").includes("<script>"));
});

test("blocks: headings, paragraphs, lists, quotes, code, rules", () => {
  const md = [
    "# Title #",
    "",
    "A paragraph",
    "over two lines.",
    "",
    "- one",
    "  - nested",
    "2) two",
    "> quoted",
    "> more",
    "",
    "```",
    "let x = 1;",
    "  # not a heading",
    "```",
    "---",
  ].join("\n");
  assert.deepEqual(parse(md), [
    { kind: "heading", level: 1, md: "Title" },
    { kind: "paragraph", md: "A paragraph over two lines." },
    { kind: "item", ordered: false, depth: 0, md: "one" },
    { kind: "item", ordered: false, depth: 1, md: "nested" },
    { kind: "item", ordered: true, depth: 0, md: "two" },
    { kind: "quote", md: "quoted more" },
    { kind: "code", text: "let x = 1;\n  # not a heading" },
    { kind: "rule" },
  ]);
  assert.deepEqual(parse(""), []);
});

test("lists nest, and a different kind of list starts a new one", () => {
  const body = toHtml("- a\n  - b\n- c\n1. d").replace(/<style>[^]*?<\/style>\n/, "");
  assert.equal(body, ["<ul>", "<li>a", "<ul>", "<li>b", "</li></ul>", "</li>", "<li>c", "</li></ul>", "<ol>", "<li>d", "</li></ol>"].join("\n"));
});

test("tasks show their boxes", () => {
  const body = toHtml("- [x] done\n- [ ] not yet").replace(/<style>[^]*?<\/style>\n/, "");
  assert.ok(body.includes("<li>☑ done") && body.includes("<li>☐ not yet"), body);
});

test("document links and images are found once each", () => {
  const md = `[a](doc:${ID}) and [b](doc:${ID}#page=2&text=x) ![x](blob:${HASH}) [c](doc:nope)`;
  assert.deepEqual(blobRefs(md), [HASH]);
  assert.deepEqual(docTarget(`doc:${ID}`), { id: ID });
  assert.deepEqual(docTarget(`doc:${ID}#page=3&text=Sow%20in`), { id: ID, at: "page=3&text=Sow%20in" });
  assert.equal(docTarget("doc:nope"), null);
  assert.equal(docTarget("https://x.org"), null);
  const notes = new Set([ID]);
  assert.equal(followIn({ id: ID }, notes), "editor", "a note opens here");
  assert.equal(followIn({ id: "01960000-0000-7000-8000-000000000009" }, notes), "app", "a PDF opens in the Reader");
  assert.equal(followIn({ id: ID, at: "page=2" }, notes), "app", "a place is for the document's app");
});

test("the corpus page is the sample note's preview", () => {
  // simplehtml's corpus keeps it, with its dumps and a pixel snapshot; this
  // keeps it in step with toHtml. Run with UPDATE_CORPUS=1 to rewrite it.
  const dir = new URL("../../../fixtures/html/corpus/editor/", import.meta.url);
  const page = toHtml(readFileSync(new URL("sample.md", import.meta.url), "utf8"));
  if (process.env.UPDATE_CORPUS) writeFileSync(new URL("sample.html", dir), page);
  assert.equal(readFileSync(new URL("sample.html", dir), "utf8"), page);
});

test("a pasted picture becomes an image line the preview shows", () => {
  const hash = "ab".repeat(32);
  assert.equal(imageLine("Paris", hash), `![Paris](blob:${hash})`);
  assert.equal(imageLine(" A [big]\nday ", hash), `![A big day](blob:${hash})`, "one line, no early end");
  assert.ok(toHtml(imageLine("x", hash)).includes(`<p><img src="blob:${hash}" alt="x"></p>`), "the preview shows it");
  assert.deepEqual(blobRefs(`text\n${imageLine("", hash)}\n`), [hash], "kept with the document");
});

test("a document's pictures go to the page by name", () => {
  const hash = "ab".repeat(32);
  assert.deepEqual(blobImages(`![a](blob:${hash}) ![b](https://example.com/b.png)`), { [`blob:${hash}`]: hash });
});

test("a document that begins with its own title isn't given it twice", () => {
  assert.ok(saysTitle("# My trip \n\nWe went.", "My trip"));
  assert.ok(!saysTitle("We went.\n\n# My trip", "My trip"));
  assert.ok(!saysTitle("# Day one", "My trip"));
  assert.ok(!saysTitle("", "My trip"));
});

test("a link to a place in a document goes into the page as a stand-in, and back", () => {
  const places: string[] = [];
  const page = toHtml(`[p2](doc:${ID}#page=2&text=Sow%20in) and [plain](doc:${ID}) and [p5](doc:${ID}#page=5)`, places);
  // The page's HTML keeps only bare-id doc: links, so places get stand-ins.
  assert.ok(page.includes(`<a href="doc:${ID}-at-0">p2</a>`), page);
  assert.ok(page.includes(`<a href="doc:${ID}">plain</a>`), page);
  assert.ok(page.includes(`<a href="doc:${ID}-at-1">p5</a>`), page);
  assert.deepEqual(places, [`doc:${ID}#page=2&text=Sow%20in`, `doc:${ID}#page=5`]);
  assert.equal(placedHref(`doc:${ID}-at-1`, places), `doc:${ID}#page=5`);
  assert.equal(placedHref(`doc:${ID}`, places), `doc:${ID}`);
  // A stand-in that names no kept place, or another document's, stays as it is.
  assert.equal(placedHref(`doc:${ID}-at-7`, places), `doc:${ID}-at-7`);
  const other = ID.replace(/^0/, "f");
  assert.equal(placedHref(`doc:${other}-at-0`, places), `doc:${other}-at-0`);
});

test("styled text pasted in becomes Markdown, cleaned", () => {
  assert.equal(
    htmlToMarkdown(
      '<h2>News</h2><p>One <b>bold</b>, <i>slanted</i> and <code>x &lt; y</code> word<br>and a <a href="https://example.com/?a=1&amp;b=2">link</a></p><ul><li>First</li><li>Second</li></ul><p>Plain</p>',
    ),
    "## News\n\nOne **bold**, *slanted* and `x \\< y` word\\\nand a [link](https://example.com/?a=1&b=2)\n\n- First\n- Second\n\nPlain",
  );
  assert.equal(htmlToMarkdown("<ol><li>a</li><li>b</li></ol>"), "1. a\n2. b");
  assert.equal(htmlToMarkdown("<blockquote><p>So it goes.</p></blockquote>"), "> So it goes.");
  assert.equal(htmlToMarkdown("<pre><code>let x = 1;\n  y()</code></pre>"), "```\nlet x = 1;\n  y()\n```");
});

test("pasted HTML can't bring scripts, styles or odd links along", () => {
  assert.equal(htmlToMarkdown('<p onclick="evil()">Hi <a href="javascript:evil()">there</a></p><script>alert(1)</script><style>p{}</style>'), "Hi there");
  assert.equal(htmlToMarkdown("<p>a * b _c_ [d]</p>"), "a \\* b \\_c\\_ \\[d\\]", "text that looks like markup stays text");
  assert.equal(htmlToMarkdown("<p>&#60;tag&#x3e; &amp;amp; &bogus; &#0;</p>"), "\\<tag\\> &amp; &bogus;");
  assert.equal(htmlToMarkdown("<p><b> </b>x</p>"), "x", "no empty bold");
  assert.equal(htmlToMarkdown(""), "");
});

test("a link to the web or an address opens in another app", () => {
  for (const href of ["https://carris.pt", "HTTP://x.example/a", "mailto:rosa@example.com"]) assert.equal(isWebAddress(href), true, href);
  for (const href of [`doc:${ID}`, "javascript:alert(1)", "file:///etc/passwd", "carris.pt"]) assert.equal(isWebAddress(href), false, href);
});
