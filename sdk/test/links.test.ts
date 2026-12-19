import assert from "node:assert/strict";
import { test } from "node:test";

import { docHref, MAX_PLACE_TEXT, parseDocHref, parsePdfPlace, pdfMarkdownLink, pdfPlaceText } from "../src/links.ts";

const ID = "01960000-0000-7000-8000-000000000001";

test("a doc: link names a document, and a place in it if it has a fragment", () => {
  assert.equal(docHref(ID), `doc:${ID}`);
  assert.equal(docHref(ID, "page=2"), `doc:${ID}#page=2`);
  assert.deepEqual(parseDocHref(`doc:${ID}`), { id: ID });
  assert.deepEqual(parseDocHref(` doc:${ID}#page=2&text=a `), { id: ID, at: "page=2&text=a" });
  assert.equal(parseDocHref("https://example.com"), null);
  assert.equal(parseDocHref("doc:"), null);
  assert.equal(parseDocHref("doc:../x"), null);
});

test("a PDF place survives a link, whatever its text", () => {
  const text = `Sow (in) March, [not] "April" & 50% *more*!`;
  const at = pdfPlaceText({ page: 3, text });
  assert.doesNotMatch(at, /[()[\]\s"'*!]/, "nothing that would end a Markdown link or an attribute");
  assert.deepEqual(parsePdfPlace(at), { page: 3, text });
  assert.deepEqual(parsePdfPlace("page=1"), { page: 1 });
  assert.deepEqual(parsePdfPlace(pdfPlaceText({ page: 2, text: "  two\n lines " })), { page: 2, text: "two lines" });
  assert.equal(parsePdfPlace("page=0"), null);
  assert.equal(parsePdfPlace("text=x"), null);
  assert.equal(parsePdfPlace("page=2&text=%E0%A4%A"), null, "bad percent-encoding");
  assert.equal(parsePdfPlace(undefined), null);
  const long = parsePdfPlace(pdfPlaceText({ page: 1, text: "é".repeat(MAX_PLACE_TEXT + 50) }));
  assert.equal(Array.from(long!.text!).length, MAX_PLACE_TEXT, "cut, by characters");
});

test("a Markdown link to PDF text quotes it and says where it is", () => {
  const md = pdfMarkdownLink(ID, "Garden [Notes]", { page: 3, text: "Sow in\nMarch" });
  assert.equal(md, `[“Sow in March” (Garden (Notes), page 3)](doc:${ID}#page=3&text=Sow%20in%20March)`);
  const long = pdfMarkdownLink(ID, "", { page: 1, text: "word ".repeat(60) });
  assert.match(long, /^\[“(word ){23}word…” \(Document, page 1\)\]\(doc:/);
});
