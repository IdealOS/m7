// The Reader's layout, remembered places and list of PDFs, apart from the UI.

import assert from "node:assert/strict";
import { test } from "node:test";

import { GAP, layout, MAX_SIDE, pageShown, pageTyped, percent, PX_PER_POINT, zoomIn, zoomOut } from "../src/layout.ts";
import { entriesFrom, entryAt } from "../src/contents.ts";
import { docKept, MAX_PLACES, placesFrom, withPlace, zoomFrom } from "../src/places.ts";
import { shelfFrom, sortShelf, type ShelfEntry } from "../src/shelf.ts";
import { fileFacts, tagsOf, tagsTyped } from "../src/facts.ts";
import { boxes, find, hit, isEmpty, ordered, selectedText, type Line } from "../src/selection.ts";

const LETTER = { width: 612, height: 792 };
const LANDSCAPE = { width: 792, height: 612 };

test("fitting the width fills the view across, less the gaps and scroll bar", () => {
  const l = layout({ fit: "width" }, { width: 636, height: 800 }, [LETTER, LETTER]);
  assert.equal(l.scale, (636 - 2 * GAP - 12) / 612);
  assert.deepEqual(l.pages[0], { width: 600, height: Math.round(792 * l.scale) });
  assert.equal(l.rowHeight, l.pages[0].height + GAP);
});

test("only a document's id comes back from what a window kept", () => {
  assert.equal(docKept({ doc: "d1" }), "d1");
  for (const v of [undefined, null, "d1", {}, { doc: 7 }, { doc: "" }, { doc: "x".repeat(65) }]) assert.equal(docKept(v), undefined);
});

test("fitting the page shows the tallest whole, and the widest across", () => {
  const tall = layout({ fit: "page" }, { width: 2000, height: 804 }, [LETTER]);
  assert.equal(tall.pages[0].height, 792, "the height decides in a wide view");
  const narrow = layout({ fit: "page" }, { width: 636, height: 5000 }, [LETTER, LANDSCAPE]);
  assert.equal(narrow.pages[1].width, 600, "the widest page decides in a narrow one");
  assert.equal(narrow.rowHeight, Math.round(792 * narrow.scale) + GAP, "rows fit the tallest page");
});

test("a percentage is of the printed size, within what a surface can be and what pdfd keeps attached", () => {
  assert.equal(layout({ scale: 1 }, { width: 800, height: 800 }, [LETTER]).scale, PX_PER_POINT);
  assert.equal(percent(layout({ scale: 1.5 }, { width: 800, height: 800 }, [LETTER]).scale), 150);
  const huge = layout({ scale: 4 }, { width: 800, height: 800 }, [LETTER]);
  assert.equal(huge.pages[0].height, MAX_SIDE, "never past a surface's side");
  const tiny = layout({ scale: 0.25 }, { width: 800, height: 1000 }, [LETTER]);
  assert.ok(1000 / tiny.rowHeight <= 10.01, `at most ten pages on screen, not ${1000 / tiny.rowHeight}`);
});

test("rows are as wide as the widest page and its gaps, so a page zoomed past the view scrolls sideways", () => {
  const fit = layout({ fit: "width" }, { width: 636, height: 800 }, [LETTER, LANDSCAPE]);
  assert.equal(fit.width, 636, "fitting the width fits the view");
  const zoomed = layout({ scale: 1.5 }, { width: 636, height: 800 }, [LETTER, LANDSCAPE]);
  assert.equal(zoomed.width, Math.round(792 * 1.5 * PX_PER_POINT) + 2 * GAP + 12);
});

test("the page shown is the first visible, but the last at the end", () => {
  assert.equal(pageShown(0, 1, false), 1);
  assert.equal(pageShown(8, 9, false), 9);
  assert.equal(pageShown(8, 9, true), 10, "scrolled to the end: the last page");
});

test("zoom steps go in and out from wherever the zoom is", () => {
  assert.deepEqual(zoomIn(PX_PER_POINT), { scale: 1.25 });
  assert.deepEqual(zoomOut(PX_PER_POINT), { scale: 0.75 });
  assert.deepEqual(zoomIn(1.1 * PX_PER_POINT), { scale: 1.25 }, "from a fit between steps");
  assert.deepEqual(zoomOut(1.1 * PX_PER_POINT), { scale: 1 });
  assert.deepEqual(zoomIn(9 * PX_PER_POINT), { scale: 4 });
  assert.deepEqual(zoomOut(0.1 * PX_PER_POINT), { scale: 0.25 });
});

test("the page field takes a page of the document and nothing else", () => {
  assert.equal(pageTyped(" 12 ", 20), 12);
  for (const bad of ["0", "21", "1.5", "", "x", "-3"]) assert.equal(pageTyped(bad, 20), undefined, bad);
});

test("places are checked when read, and the latest kept", () => {
  assert.deepEqual(zoomFrom({ fit: "page" }), { fit: "page" });
  assert.deepEqual(zoomFrom({ scale: 2 }), { scale: 2 });
  for (const bad of [null, {}, { fit: "both" }, { scale: 0 }, { scale: 100 }, "width"]) assert.equal(zoomFrom(bad), undefined);
  const stored = { a: { page: 3, zoom: { fit: "width" } }, b: { page: 0, zoom: { fit: "width" } }, c: { page: 2, zoom: {} }, d: 7 };
  assert.deepEqual(placesFrom(stored), { a: { page: 3, zoom: { fit: "width" } } });
  assert.deepEqual(placesFrom([1, 2]), {});

  let places = {};
  for (let i = 0; i < MAX_PLACES + 5; i++) places = withPlace(places, `doc${i}`, { page: 1, zoom: { fit: "width" } });
  places = withPlace(places, "doc10", { page: 9, zoom: { scale: 2 } });
  const ids = Object.keys(places);
  assert.equal(ids.length, MAX_PLACES);
  assert.equal(ids[0], "doc5", "the longest unread went; doc10 moved, so none more");
  assert.equal(ids.at(-1), "doc10", "the latest goes last");
});

test("the contents are checked when read, and a page is under the last entry at or before it", () => {
  const entries = entriesFrom(
    [
      { title: "One", page: 1, depth: 0 },
      { title: "  ", page: 3, depth: 1 },
      { title: "Nowhere", depth: 0 },
      { title: "Past the end", page: 99, depth: 9 },
      { title: 7, page: 2, depth: 0 },
      { title: "Three", page: 5, depth: 0 },
    ],
    10,
  );
  assert.deepEqual(entries, [
    { title: "One", page: 1, depth: 0 },
    { title: "Untitled", page: 3, depth: 1 },
    { title: "Nowhere", depth: 0 },
    { title: "Past the end", depth: 6 },
    { title: "Three", page: 5, depth: 0 },
  ]);
  assert.deepEqual(entriesFrom("x", 10), []);
  assert.equal(entryAt(entries, 1), 0);
  assert.equal(entryAt(entries, 4), 1);
  assert.equal(entryAt(entries, 9), 4);
  assert.equal(entryAt([{ title: "Late", page: 3, depth: 0 }], 1), undefined);
});

test("the library's PDFs are listed with their file name, title, date, page count and tags", () => {
  const shelf = shelfFrom([
    {
      id: "a",
      data: { title: " Invoice 2026-0142 ", pages: 1, created: 1_790_000_000_000, source: { path: "Mail/inv-0142.PDF" }, tags: ["bills", "", "2026"] },
    },
    { id: "b", data: { title: "  ", pages: 3, source: { path: "Documents/Ideal OS Quick Start.pdf" } } },
    { id: "c", data: { pages: "many", created: "today", tags: "x", source: { path: "Documents/" } } },
    { id: "d", data: { title: "Epoch", pages: 0, created: 0, source: { path: "epoch.pdf" } } },
    { id: "e", data: { title: "Far off", pages: 1.5, created: 1e300 } },
  ]);
  assert.deepEqual(shelf, [
    { id: "a", name: "inv-0142.PDF", title: "Invoice 2026-0142", created: 1_790_000_000_000, pages: 1, tags: "bills, 2026" },
    { id: "b", name: "Ideal OS Quick Start.pdf", title: "Ideal OS Quick Start", pages: 3, tags: "" },
    { id: "c", name: "", title: "Untitled document", tags: "" },
    { id: "d", name: "epoch.pdf", title: "Epoch", created: 0, tags: "" },
    { id: "e", name: "", title: "Far off", tags: "" },
  ]);
});

const SHELF: ShelfEntry[] = [
  { id: "1", name: "trail.pdf", title: "ridge Loop", created: 300, pages: 10, tags: "hikes" },
  { id: "2", name: "Invoice.pdf", title: "Invoice", created: 100, pages: 2, tags: "bills" },
  { id: "3", name: "", title: "Émile", tags: "" },
  { id: "4", name: "guide.pdf", title: "Quick Start", created: 200, pages: 9, tags: "Guide" },
];
const ids = (entries: ShelfEntry[], key: string, dir: "asc" | "desc") => sortShelf(entries, { key, dir }).map((e) => e.id).join("");

test("the table sorts by each column both ways, case and accents aside, with blanks always last", () => {
  assert.equal(ids(SHELF, "title", "asc"), "3241");
  assert.equal(ids(SHELF, "title", "desc"), "1423");
  assert.equal(ids(SHELF, "name", "asc"), "4213");
  assert.equal(ids(SHELF, "name", "desc"), "1243");
  assert.equal(ids(SHELF, "created", "asc"), "2413");
  assert.equal(ids(SHELF, "created", "desc"), "1423");
  assert.equal(ids(SHELF, "pages", "asc"), "2413", "as numbers: 2, 9, 10");
  assert.equal(ids(SHELF, "pages", "desc"), "1423");
  assert.equal(ids(SHELF, "tags", "asc"), "2413");
  assert.equal(ids(SHELF, "tags", "desc"), "1423");
  assert.equal(SHELF.map((e) => e.id).join(""), "1234", "the entries given stay as they were");
});

test("documents the same in a column go by title, then id, whichever way it's sorted", () => {
  const same: ShelfEntry[] = [
    { id: "z", name: "", title: "Beta", pages: 1, tags: "" },
    { id: "y", name: "", title: "beta", pages: 1, tags: "" },
    { id: "x", name: "", title: "Alpha", pages: 1, tags: "" },
  ];
  assert.equal(ids(same, "pages", "asc"), "xyz");
  assert.equal(ids(same, "pages", "desc"), "xyz");
  assert.equal(ids(same, "tags", "asc"), "xyz", "blanks too");
  assert.equal(ids(same, "tags", "desc"), "xyz", "blanks too");
  assert.equal(ids(same, "title", "desc"), "yzx", "the same title goes by id");
});

test("tags are typed as a list separated by commas: trimmed, without # or repeats", () => {
  assert.deepEqual(tagsTyped(" travel, #Lisbon ,, travel, lisbon,  #2026 "), ["travel", "Lisbon", "2026"]);
  assert.deepEqual(tagsTyped(""), []);
  assert.deepEqual(tagsOf({ tags: ["a", "", 3, " ", "b", "a"] }), ["a", "b"]);
  assert.deepEqual(tagsOf({ tags: "a" }), []);
  assert.deepEqual(tagsOf(undefined), []);
});

test("the Details list what the file says that isn't edited there", () => {
  assert.deepEqual(fileFacts({ pages: 3, subject: " Trails ", keywords: "" }), ["3 pages", "Subject: Trails"]);
  assert.deepEqual(fileFacts({ pages: 1, keywords: "hike, map" }), ["1 page", "Keywords: hike, map"]);
  assert.deepEqual(fileFacts(undefined), []);
});

/** A line of `text` at `y`, each character 10 points wide from x = 100. */
function line(text: string, y: number): Line {
  const n = Array.from(text).length;
  return { text, x0: 100, y0: y, x1: 100 + 10 * n, y1: y + 12, xs: Array.from({ length: n }, (_, i) => 100 + 10 * i) };
}
const page = [line("Beans and peas", 100), line("Sow in March", 120)];

test("a press lands between the characters nearest it, on the line it's in or nearest", () => {
  assert.deepEqual(hit(page, 100, 105), { line: 0, char: 0 });
  assert.deepEqual(hit(page, 116, 105), { line: 0, char: 2 }, "past the middle of the second character");
  assert.deepEqual(hit(page, 500, 105), { line: 0, char: 14 }, "right of the line: its end");
  assert.deepEqual(hit(page, 0, 125), { line: 1, char: 0 }, "left of the line: its start");
  assert.deepEqual(hit(page, 130, 400), { line: 1, char: 3 }, "below everything: the last line");
  assert.equal(hit([], 1, 1), null);
});

test("what's selected is its lines' parts, either way round, with a box for each", () => {
  const s = { anchor: { line: 1, char: 3 }, focus: { line: 0, char: 6 } };
  assert.deepEqual(ordered(s), [s.focus, s.anchor]);
  assert.equal(selectedText(page, s), "and peas\nSow");
  assert.deepEqual(boxes(page, s), [
    { x0: 160, y0: 100, x1: 240, y1: 112 },
    { x0: 100, y0: 120, x1: 130, y1: 132 },
  ]);
  assert.ok(isEmpty({ anchor: { line: 0, char: 2 }, focus: { line: 0, char: 2 } }));
  assert.ok(isEmpty(null));
  assert.equal(selectedText(page, null), "");
});

test("a link's text is found across lines, case, spaces and quotes aside", () => {
  const found = find(page, "PEAS  sow-in");
  assert.deepEqual(found, { anchor: { line: 0, char: 10 }, focus: { line: 1, char: 6 } });
  assert.equal(selectedText(page, found), "peas\nSow in");
  assert.equal(find(page, "tomatoes"), null);
  assert.equal(find(page, " … "), null, "nothing to look for");
});

test("a later place the text comes on a page is found by its count", () => {
  const twice = [line("Sow peas, then", 100), line("more PEAS later", 120)];
  assert.deepEqual(find(twice, "peas", 1), { anchor: { line: 1, char: 5 }, focus: { line: 1, char: 9 } });
  assert.equal(find(twice, "peas", 2), null);
});

import { indexPages, matchesIn, matchesSummary, MAX_MATCHES, snippetText } from "../src/matches.ts";

test("finding words lists each match with its page, in page order, case aside", () => {
  const pages = indexPages([
    { page: 3, text: "Nothing to see" },
    { page: 2, text: "Beans and peas\nSow PEAS in March" },
    { page: 1, text: "Peas" },
  ]);
  const found = matchesIn(pages, "peas");
  assert.deepEqual(
    found.map((m) => [m.page, m.nth, m.hit]),
    [
      [1, 0, "Peas"],
      [2, 0, "peas"],
      [2, 1, "PEAS"],
    ],
  );
  assert.deepEqual(found[2], { page: 2, nth: 1, before: "Beans and peas Sow ", hit: "PEAS", after: " in March" }, "line breaks as spaces");
  assert.equal(matchesSummary(found, undefined, "en-US"), "3 matches on 2 pages");
});

test("a match is found across a line break and quotes, as a link's text is", () => {
  const pages = indexPages([{ page: 1, text: "the \u201cQuick\nStart\u201d guide" }]);
  const [m] = matchesIn(pages, "quick start");
  assert.equal(m.hit, "Quick Start");
  assert.equal(m.before, "the \u201c");
  assert.equal(m.after, "\u201d guide");
});

test("an empty search, or one with no letters or digits, finds nothing", () => {
  const pages = indexPages([{ page: 1, text: "a - b" }]);
  assert.deepEqual(matchesIn(pages, ""), []);
  assert.deepEqual(matchesIn(pages, "  - "), []);
  assert.deepEqual(matchesIn(pages, "zebra"), []);
  assert.equal(matchesSummary([]), "No matches");
});

test("a match's text is cut to a few words either side, at spaces", () => {
  const long = "one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen";
  const [m] = matchesIn(indexPages([{ page: 4, text: long }]), "nine");
  assert.equal(m.before, "…six seven eight ");
  assert.equal(snippetText(m), "…six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen…");
  assert.equal(m.after, " ten eleven twelve thirteen fourteen fifteen sixteen…");
});

test("at most so many matches are listed, and the summary says so", () => {
  const pages = indexPages([{ page: 1, text: "ab ".repeat(30) }, { page: 2, text: "ab" }]);
  const some = matchesIn(pages, "ab", 5);
  assert.equal(some.length, 5);
  assert.equal(matchesSummary(some, 5, "en-US"), "The first 5 matches on 1 page");
  const many = Array.from({ length: 1000 }, () => some[0]!);
  assert.equal(matchesSummary(many, 1000, "en-US"), "The first 1,000 matches on 1 page");
  assert.equal(matchesSummary(many, 1000, "de-DE"), "The first 1.000 matches on 1 page");
  assert.equal(matchesIn(pages, "AB").length, 31);
  assert.equal(MAX_MATCHES, 1000);
});

import { summaryFailure, textOfPages, SUMMARY_SEND_CHARS } from "../src/summary-text.ts";

test("a summary reads the first pages in order, cut to what's sent", () => {
  assert.equal(textOfPages([{ page: 2, text: " two " }, { page: 1, text: "one" }, { page: 3, text: "" }]), "one\n\ntwo");
  assert.equal(textOfPages([{ page: 1, text: "x".repeat(9000) }]).length, SUMMARY_SEND_CHARS);
  assert.match(summaryFailure("no_model", ""), /Ask app/);
  assert.match(summaryFailure("failed", "boom"), /boom/);
});
