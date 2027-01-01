import assert from "node:assert/strict";
import { test } from "node:test";

import { areaOf, placeOf } from "../src/address.ts";
import { added, allOf, type Book, bookChangeOf, bookData, bookPatch, type BookPuts, called, copyOf, cutTo, deleted, idsOf, incoming, makeBook, movedIn, note, nothing, readBook, renamed, shuffled, wrongName } from "../src/book.ts";
import { Calc, type Cell } from "../src/calc.ts";
import { clipOf } from "../src/sheet.ts";
import { isFault } from "../src/values.ts";

/** A spreadsheet with these sheets, each with its name as its id. */
const book = (sheets: Record<string, Record<string, Cell>>): Book => readBook({ sheets: Object.fromEntries(Object.entries(sheets).map(([name, cells], order) => [name, { name, order, cells }])) });
const calcOf = (b: Book) => new Calc(b.sheets, (n) => called(b, n));
const shows = (c: Calc, sheet: string, name: string) => {
  const v = c.value(name, sheet);
  return isFault(v) ? v.code : v;
};
const edit = (b: Book, puts: BookPuts | null) => {
  const c = bookChangeOf(b, puts!)!;
  makeBook(b, c);
  return c;
};
const cells = (b: Book, id: string) => Object.fromEntries([...b.sheets.get(id)!.cells].sort(([a], [c]) => (a < c ? -1 : 1)));
const area = (a: string, b = a) => areaOf(placeOf(a)!, placeOf(b)!);

test("a formula uses cells on another sheet, and hears when they change", () => {
  const b = book({ Costs: { B4: 5, B5: "=B4*2" }, "This year": { A1: "=Costs!B4+1", A2: "=SUM(costs!B4:B5)", A3: "=SUM(COSTS!B:B)", A4: "=Gone!A1", A5: "=SUM(Gone!A1:A9)" }, "It's": { A1: "='This year'!A2+'This year'!$A$1" }, Über: { A1: "='It''s'!A1", A2: "=Über!A1" } });
  const c = calcOf(b);
  assert.deepEqual(["A1", "A2", "A3", "A4", "A5"].map((n) => shows(c, "This year", n)), [6, 15, 15, "#REF!", "#REF!"]);
  assert.equal(shows(c, "Über", "A2"), 21);
  b.sheets.get("Costs")!.cells.set("B4", 10);
  c.changed(["B4"], "Costs");
  assert.equal(shows(c, "Über", "A2"), 41);
  assert.equal(shows(c, "This year", "A3"), 30);
  // Its own B4 is another cell.
  assert.equal(shows(c, "This year", "B4"), null);
});

test("a ring round two sheets is found", () => {
  const c = calcOf(book({ A: { A1: "=B!A1" }, B: { A1: "=A!A1+1", A2: "=A2" } }));
  assert.deepEqual([shows(c, "A", "A1"), shows(c, "B", "A1"), shows(c, "B", "A2")], ["#CIRCULAR!", "#CIRCULAR!", "#CIRCULAR!"]);
});

test("formulas follow a sheet that's renamed, and one undo takes it all back", () => {
  const was = { Costs: { A1: 1, A2: "=Costs!A1" }, Sum: { A1: '=costs!A1&"Costs!A1"', A2: "=SUM(Costs!$A$1:A2)", A3: "=A1" } };
  const b = book(was);
  const c = edit(b, renamed(b, "Costs", "Bob's costs"));
  assert.deepEqual(cells(b, "Sum"), { A1: `='Bob''s costs'!A1&"Costs!A1"`, A2: "=SUM('Bob''s costs'!$A$1:A2)", A3: "=A1" });
  assert.equal(cells(b, "Costs").A2, "='Bob''s costs'!A1");
  assert.equal(shows(calcOf(b), "Sum", "A2"), 2);
  makeBook(b, c, true);
  assert.deepEqual(bookData(b), bookData(book(was)));
  // Names that could be read as something else are in quotes.
  for (const [name, text] of [["Q1", "='Q1'!A1"], ["2026", "='2026'!A1"], ["Jan_26", "=Jan_26!A1"], ["R1C1", "='R1C1'!A1"]] as const) {
    const n = book({ Costs: { A1: 7 }, Sum: { A1: "=Costs!A1" } });
    edit(n, renamed(n, "Costs", name));
    assert.equal(cells(n, "Sum").A1, text);
    assert.equal(shows(calcOf(n), "Sum", "A1"), 7);
  }
});

test("a sheet deleted leaves #REF!, and comes back as it was", () => {
  const was = { Costs: { A1: 1 }, Sum: { A1: "=Costs!A1+1", A2: "=SUM(Costs!A:A)", A3: 3 } };
  const b = book(was);
  const c = edit(b, deleted(b, "Costs"));
  assert.deepEqual(idsOf(b), ["Sum"]);
  assert.deepEqual(cells(b, "Sum"), { A1: "=#REF!+1", A2: "=SUM(#REF!)", A3: 3 });
  makeBook(b, c, true);
  assert.deepEqual(bookData(b), bookData(book(was)));
  makeBook(b, c);
  // The last one stays.
  makeBook(b, bookChangeOf(b, deleted(b, "Sum"))!);
  assert.deepEqual(idsOf(b), ["Sum"]);
});

test("sheets are added at the end with a name that's free, and moved", () => {
  const b = book({ "Sheet 3": {}, b: {} });
  edit(b, added(b, "new"));
  assert.equal(b.tabs.get("new")!.name, "Sheet 4");
  edit(b, shuffled(b, "new", -1));
  assert.deepEqual(idsOf(b), ["Sheet 3", "new", "b"]);
  edit(b, shuffled(b, "Sheet 3", 9));
  assert.deepEqual(idsOf(b), ["new", "b", "Sheet 3"]);
});

test("a sheet's name is one Excel takes, and no other's", () => {
  const b = book({ Costs: {}, Sum: {} });
  for (const bad of ["", "a/b", "a:b", "[a]", "'a", "x".repeat(32), "COSTS"]) assert.notEqual(wrongName(b, "Sum", bad), null, bad);
  for (const good of ["sum", "Bob's", "2026 – été", "x".repeat(31)]) assert.equal(wrongName(b, "Sum", good), null, good);
});

test("a row put in one sheet moves what the others name on it, and only that", () => {
  const b = book({ Costs: { A2: 1, B1: "=A2+Sum!A2" }, Sum: { A1: "=Costs!A2+A2", A2: "=SUM(costs!A1:A2)" } });
  edit(b, movedIn(b, "Costs", { axis: "row", at: 1, count: 1 }));
  assert.deepEqual(cells(b, "Sum"), { A1: "=Costs!A3+A2", A2: "=SUM(costs!A1:A3)" });
  assert.deepEqual(cells(b, "Costs"), { A3: 1, B1: "=A3+Sum!A2" });
  edit(b, movedIn(b, "Costs", { axis: "row", at: 2, count: -1 }));
  assert.equal(cells(b, "Sum").A1, "=#REF!+A2");
});

test("cells cut to another sheet are followed there", () => {
  const b = book({ One: { A1: 1, A2: "=A1+C1+Two!B1", B1: "=A1", B2: "=One!A1", C1: 3 }, Two: { A1: "=One!A1+One!C1", B1: 2 } });
  const clip = clipOf(b.sheets.get("One")!, area("A1", "A2"), true, "");
  const before = [6, 1, 1, 4];
  const c = calcOf(b);
  assert.deepEqual([shows(c, "One", "A2"), shows(c, "One", "B1"), shows(c, "One", "B2"), shows(c, "Two", "A1")], before);
  edit(b, cutTo(b, clip, "One", "Two", placeOf("D5")!));
  assert.deepEqual(cells(b, "One"), { B1: "=Two!D5", B2: "=Two!D5", C1: 3 });
  assert.deepEqual(cells(b, "Two"), { A1: "=D5+One!C1", B1: 2, D5: 1, D6: "=D5+One!C1+B1" });
  const d = calcOf(b);
  assert.deepEqual([shows(d, "Two", "D6"), shows(d, "One", "B1"), shows(d, "One", "B2"), shows(d, "Two", "A1")], before);
});

/** What a merge patch makes of a document. */
const merged = (to: unknown, patch: Record<string, unknown>): Record<string, unknown> => {
  const out: Record<string, unknown> = typeof to === "object" && to !== null ? { ...to } : {};
  for (const [k, v] of Object.entries(patch)) {
    if (v === null) delete out[k];
    else out[k] = typeof v === "object" ? merged(out[k], v as Record<string, unknown>) : v;
  }
  return out;
};

test("what's saved reads back, and only what changed is sent", () => {
  const b = book({ Costs: { A1: 1 }, Sum: { A1: "=Costs!A1" } });
  assert.deepEqual(readBook(bookData(b)), b);
  let doc = bookData(b);
  const save = (puts: BookPuts) => {
    const old = readBook(doc);
    const pending = nothing();
    note(pending, makeBook(b, bookChangeOf(b, puts)!));
    const patch = bookPatch(b, pending, old)!;
    doc = merged(doc, patch);
    assert.deepEqual(readBook(doc), readBook(bookData(b)));
    return patch;
  };
  assert.deepEqual(save(renamed(b, "Costs", "Out")), { sheets: { Costs: { name: "Out", order: 0 }, Sum: { cells: { A1: "=Out!A1" } } } });
  save(added(b, "x"));
  save({ sheets: [["x", { cells: [["B2", 5]], looks: [["B2", { bold: true }]] }]] });
  save(shuffled(b, "x", -2));
  assert.deepEqual(save(deleted(b, "Costs")), { sheets: { Costs: null, Sum: { cells: { A1: "=#REF!" } } } });
  assert.equal(bookPatch(b, nothing(), b), null);
  const all = nothing();
  note(all, allOf(b));
  assert.equal(bookPatch(b, all, readBook(doc)), null);
});

test("a copy is the same, and stays as it was", () => {
  const b = readBook({ sheets: { main: { name: "A", order: 0, cells: { A1: 1 }, looks: { A1: { bold: true } }, widths: { A: 50 }, frozen: { rows: 1 } }, two: { name: "B", order: 1, cells: { A1: "=A!A1" } } } });
  const was = copyOf(b);
  assert.deepEqual(was, b);
  const main = b.sheets.get("main")!;
  main.cells.set("A1", 2);
  main.looks.delete("A1");
  main.widths.set("A", 60);
  main.frozen.clear();
  b.sheets.delete("two");
  b.tabs.delete("two");
  assert.deepEqual(was, readBook(bookData(was)));
  assert.equal(was.sheets.get("main")!.cells.get("A1"), 1);
  assert.deepEqual([...was.tabs.keys()], ["main", "two"]);
  assert.equal(was.sheets.get("main")!.frozen.get("rows"), 1);
});

test("a document from before there were several, and what's left of a deleted one", () => {
  assert.deepEqual([...readBook({ sheets: { main: { cells: { A1: 1 } } } }).tabs], [["main", { name: "Sheet 1", order: 0 }]]);
  assert.deepEqual(idsOf(readBook({})), ["main"]);
  const b = readBook({ sheets: { main: {}, x: { cells: { A1: 1 } }, y: { name: "Sheet 1", order: 1 }, z: 4 } });
  assert.deepEqual([...b.tabs.values()].map((t) => t.name), ["Sheet 1", "Sheet 1 2"]);
});

test("what's changed elsewhere comes in, but not over what's changed here", () => {
  const b = book({ One: { A1: 1, A2: 2 }, Two: { A1: 1 } });
  const pending = nothing();
  const mine = (puts: BookPuts) => note(pending, makeBook(b, bookChangeOf(b, puts)!));
  mine({ sheets: [["One", { cells: [["A1", "mine"]] }]] });
  mine(added(b, "new"));
  mine(deleted(b, "Two"));
  const theirs = book({ One: { A1: "theirs", A2: "theirs" }, Two: { A1: "theirs" }, Three: { A1: "=One!A2" } });
  makeBook(b, bookChangeOf(b, incoming(b, theirs, pending))!);
  assert.deepEqual(cells(b, "One"), { A1: "mine", A2: "theirs" });
  assert.deepEqual([...b.tabs.keys()].sort(), ["One", "Three", "new"]);
  assert.deepEqual([...b.sheets.keys()].sort(), ["One", "Three", "new"]);
  assert.deepEqual(cells(b, "Three"), { A1: "=One!A2" });
});
