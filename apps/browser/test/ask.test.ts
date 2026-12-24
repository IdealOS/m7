import assert from "node:assert/strict";
import { test } from "node:test";

import { cellText, columnWidths, idColumn, rowDoc, runFailure, summary, writeFailure, type SqlResult } from "../src/ask.ts";

const r: SqlResult = {
  columns: ["id", "title", "year"],
  rows: [
    ["0190-aaaa", "So What", 1959],
    [null, "Take\nFive", 1959.456],
  ],
  truncated: false,
};

test("cells show values on one line, numbers rounded", () => {
  assert.equal(cellText(null), "");
  assert.equal(cellText("Take\nFive"), "Take Five");
  assert.equal(cellText(1959), "1959");
  assert.equal(cellText(1959.456), "1959.46");
  assert.equal(cellText(true), "true");
});

test("rows with an id open their document", () => {
  assert.equal(idColumn(r), 0);
  assert.equal(rowDoc(r, 0), "0190-aaaa");
  assert.equal(rowDoc(r, 1), null);
  assert.equal(rowDoc({ ...r, columns: ["a", "title", "year"] }, 0), null);
});

test("columns are as wide as what's in them, within bounds", () => {
  const w = columnWidths(r);
  assert.equal(w.length, 3);
  assert.ok(w.every((x) => x >= 60 && x <= 260));
});

test("the summary counts rows and says when there were more", () => {
  assert.equal(summary(r, 1.25, "en-US"), "2 rows · 1.3 s");
  assert.equal(summary({ ...r, rows: [], truncated: false }, 12.4), "Nothing found · 12 s");
  assert.equal(summary({ ...r, rows: [r.rows[0]!], truncated: true }, 2, "en-US"), "1+ row · 2.0 s");
  assert.equal(summary({ ...r, rows: Array.from({ length: 1000 }, () => []), truncated: true }, 12, "de-DE"), "1.000+ rows · 12 s");
});

test("failures are said plainly", () => {
  assert.match(writeFailure("no_model", ""), /No language model/);
  assert.match(writeFailure("failed", "boom"), /boom/);
  assert.match(runFailure("no such column: genres"), /genres.*another way/);
});
