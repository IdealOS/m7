import assert from "node:assert/strict";
import { test } from "node:test";

import { areaOf, nameOf, placeOf, ROWS } from "../src/address.ts";
import { bookOf, type BookPuts, cutTo, movedIn } from "../src/book.ts";
import { type Cell, MAIN } from "../src/calc.ts";
import { asData, type Axis, changeOf, cleared, clipOf, draftOf, empty, filled, type Look, make, pasteArea, pasted, pastedText, patchFor, type Puts, readSheet, restyled, rowsOf, shown, textOfRows, typed, usedIn } from "../src/sheet.ts";
import { Fault } from "../src/values.ts";

const sheet = (cells: Record<string, Cell>, looks: Record<string, Look> = {}) => {
  const s = empty();
  for (const [k, v] of Object.entries(cells)) s.cells.set(k, v);
  for (const [k, v] of Object.entries(looks)) s.looks.set(k, v);
  return s;
};
const area = (a: string, b = a) => areaOf(placeOf(a)!, placeOf(b)!);
/** `s` with `puts` in it, and the cells it has then. */
const after = (s: ReturnType<typeof sheet>, puts: Puts | null) => {
  const c = changeOf(s, puts!);
  if (c) make(s, c);
  return Object.fromEntries([...s.cells].sort(([a], [b]) => (a < b ? -1 : 1)));
};

/** What an edit of a spreadsheet with only `s` in it puts there. */
const only = (p: BookPuts | null): Puts | null => p && new Map(p.sheets).get(MAIN)!;
const moved = (s: ReturnType<typeof sheet>, axis: Axis, at: number, count: number) => only(movedIn(bookOf(s), MAIN, { axis, at, count }));
const movedTo = (s: ReturnType<typeof sheet>, clip: Parameters<typeof cutTo>[1], at: Parameters<typeof cutTo>[4]) => only(cutTo(bookOf(s), clip, MAIN, MAIN, at));

test("what's typed reads back as it was typed", () => {
  const s = sheet({});
  for (const text of ["12", "hello", "=A1+1", "'12", "'=A1", "''tis", "TRUE", "'true", "=", " a "]) {
    after(s, { cells: [["A1", undefined]] });
    after(s, typed(s, "A1", text));
    const draft = draftOf(s.cells.get("A1"), undefined);
    assert.equal(draft, text === "=" ? "'=" : text);
    const was = s.cells.get("A1");
    after(s, typed(s, "A1", draft));
    assert.equal(s.cells.get("A1"), was, text);
  }
  after(s, typed(s, "A1", "=sum(a1:a2"));
  assert.equal(s.cells.get("A1"), "=sum(a1:a2)");
});

test("typing money or a date sets the format, and a cell with one keeps it", () => {
  const s = sheet({});
  after(s, typed(s, "A1", "$1,200.5"));
  assert.deepEqual(s.looks.get("A1"), { format: "money", symbol: "$", places: 2 });
  assert.equal(shown(1200.5, s.looks.get("A1")), "$1,200.50");
  after(s, typed(s, "A1", "12%"));
  assert.equal(s.looks.get("A1")!.format, "money");
  after(s, typed(s, "B1", "2026-12-31"));
  assert.equal(draftOf(s.cells.get("B1"), s.looks.get("B1")), "2026-12-31");
});

test("cells show as their format says", () => {
  assert.equal(shown(0.1 + 0.2, undefined), "0.3");
  assert.equal(shown(-1234.5, { format: "money", symbol: "€" }), "-€1,234.50");
  assert.equal(shown(0.125, { format: "percent", places: 1 }), "12.5%");
  assert.equal(shown(1234.5, { format: "number" }), "1,235");
  assert.equal(shown(1234.5, { places: 2 }), "1234.50");
  assert.equal(shown(46387, { format: "date" }), "2026-12-31");
  assert.equal(shown("a", { format: "money" }), "a");
  assert.equal(shown(new Fault("#N/A"), undefined), "#N/A");
  assert.equal(shown(null, { format: "money" }), "");
});

test("a change is undone, but not over someone else's", () => {
  const s = sheet({ A1: 1, B1: 2 });
  const c = changeOf(s, { cells: [["A1", 5], ["B1", undefined], ["C1", undefined]] })!;
  assert.equal(c.cells!.size, 2);
  make(s, c);
  s.cells.set("B1", 99);
  assert.deepEqual(make(s, c, true).cells, ["A1"]);
  assert.deepEqual(Object.fromEntries(s.cells), { A1: 1, B1: 99 });
  assert.equal(changeOf(s, { cells: [["A1", 1]] }), null);
});

test("a sheet saved and read is the same, and what's wrong in one is left out", () => {
  const s = sheet({ A1: 1, B2: "=A1" }, { A1: { bold: true, fill: "#ffee00" } });
  s.widths.set("B", 200);
  assert.deepEqual(readSheet(asData(s)), s);
  const bad = readSheet({ cells: { A1: 1, a2: 2, A3: { x: 1 }, A99999: 1 }, looks: { A1: { bold: "yes" }, B1: { color: "red", places: 99 } }, widths: { A: 1, "1": 5 } });
  assert.deepEqual([...bad.cells], [["A1", 1]]);
  assert.deepEqual([...bad.looks], [["B1", { places: 10 }]]);
  assert.deepEqual([...bad.widths], [["A", 24]]);
  assert.deepEqual(readSheet({}), empty());
});

test("only what changed is saved", () => {
  const old = sheet({ A1: 1, B1: 2 }, { A1: { bold: true, italic: true } });
  const now = sheet({ A1: 1, C1: 3 }, { A1: { italic: true, color: "#000000" } });
  const all = new Set(["A1", "B1", "C1"]);
  assert.deepEqual(patchFor(now, { cells: all, looks: all, columns: new Set(), widths: new Set(), heights: new Set(), frozen: new Set(), merged: new Set(), charts: new Set() }, old), {
    cells: { B1: null, C1: 3 },
    looks: { A1: { bold: null, italic: true, color: "#000000" } },
  });
  assert.equal(patchFor(old, { cells: all, looks: all, columns: all, widths: all, heights: all, frozen: all, merged: all, charts: all }, old), null);
});

test("a row put in moves cells down and formulas with them", () => {
  const s = sheet({ A1: 1, A2: 2, A3: "=SUM(A1:A2)", B1: "=$A$2", B3: "=SUM(A:A)" }, { A1: { bold: true } });
  assert.deepEqual(after(s, moved(s, "row", 1, 1)), { A1: 1, A3: 2, A4: "=SUM(A1:A3)", B1: "=$A$3", B4: "=SUM(A:A)" });
  assert.deepEqual([...s.looks.keys()].sort(), ["A1", "A2"]);
});

test("rows taken out leave formulas what's left", () => {
  const s = sheet({ A1: 1, A2: 2, A3: 3, A4: 4, B5: "=SUM(A2:A4)", C5: "=A3", D5: "=SUM(A3:A3)" });
  assert.deepEqual(after(s, moved(s, "row", 2, -2)), { A1: 1, A2: 2, B3: "=SUM(A2:A2)", C3: "=#REF!", D3: "=SUM(#REF!)" });
  const t = sheet({ A1: "=SUM(B2:B5)" });
  assert.deepEqual(after(t, moved(t, "row", 1, -2)), { A1: "=SUM(B2:B3)" });
});

test("columns move with their widths", () => {
  const s = sheet({ A1: 1, B1: "=A1", C1: "=B1" });
  s.widths.set("B", 200);
  assert.deepEqual(after(s, moved(s, "col", 0, 1)), { B1: 1, C1: "=B1", D1: "=C1" });
  assert.deepEqual([...s.widths], [["C", 200]]);
  assert.deepEqual(after(s, moved(s, "col", 2, -1)), { B1: 1, C1: "=#REF!" });
  assert.equal(s.widths.size, 0);
});

test("a row isn't put in if it'd push something off the end", () => {
  assert.equal(moved(sheet({ A10000: 1 }), "row", 0, 1), null);
  const s = sheet({ A1: "=A10000" });
  assert.deepEqual(after(s, moved(s, "row", 1, 1)), { A1: "=#REF!" });
});

test("undoing a row taken out puts it all back", () => {
  const s = sheet({ A1: 1, A2: 2, A3: "=A2+A1" }, { A2: { bold: true } });
  const was = structuredClone(asData(s));
  const c = changeOf(s, moved(s, "row", 1, -1)!)!;
  make(s, c);
  assert.equal(s.cells.get("A2"), "=#REF!+A1");
  make(s, c, true);
  assert.deepEqual(readSheet(was), readSheet(asData(s)));
});

test("copying adjusts formulas", () => {
  const s = sheet({ A1: 1, B1: "=A1*2" }, { B1: { bold: true } });
  const clip = clipOf(s, area("B1"), false, "");
  assert.deepEqual(after(s, pasted(clip, area("B2", "B3"))), { A1: 1, B1: "=A1*2", B2: "=A2*2", B3: "=A3*2" });
  assert.deepEqual(s.looks.get("B3"), { bold: true });
});

test("pasting fills the selection if it goes into it evenly", () => {
  assert.deepEqual(pasteArea(1, 1, area("A1", "B3")), area("A1", "B3"));
  assert.deepEqual(pasteArea(2, 1, area("A1", "B4")), area("A1", "B4"));
  assert.deepEqual(pasteArea(2, 1, area("A1", "A3")), area("A1", "A2"));
  assert.deepEqual(pasteArea(5, 2, { ...area("A1"), top: 9998, bottom: 9998 }).bottom, 9999);
});

test("filling down copies the first row", () => {
  const s = sheet({ A1: 5, B1: "=A1", B2: 9 });
  assert.deepEqual(after(s, filled(s, area("A1", "B3"), false)), { A1: 5, A2: 5, A3: 5, B1: "=A1", B2: "=A2", B3: "=A3" });
  assert.deepEqual(after(s, cleared(s, area("A2", "B3"))), { A1: 5, B1: "=A1" });
});

test("text from another spreadsheet becomes cells", () => {
  assert.deepEqual(rowsOf('a\t"b\n""c"""\r\n1\t\n'), [["a", 'b\n"c"'], ["1", ""]]);
  assert.deepEqual(rowsOf('5" pipe\tx'), [['5" pipe', "x"]]);
  assert.deepEqual(rowsOf(""), [[""]]);
  const rows = [["a\tb", 'say "x"'], ["", "2"]];
  assert.deepEqual(rowsOf(textOfRows(rows)), rows);
  const s = sheet({ B2: "old" });
  assert.deepEqual(after(s, pastedText(s, [["1", "x"], ["$2"]], area("A1"))), { A1: 1, A2: 2, B1: "x" });
});

test("a look with nothing left in it goes", () => {
  const s = sheet({}, { A1: { bold: true } });
  after(s, restyled(s, area("A1", "A2"), (l) => ({ ...l, bold: undefined })));
  assert.equal(s.looks.size, 0);
  assert.equal(nameOf(0, 0), "A1");
});

test("what's cut moves, and formulas go on naming it", () => {
  const cells = { A1: 5, A2: 7, A3: "=A1+$A$2+D1", B1: "=SUM(A1:A2)", B2: "=SUM(A1:A9)", D1: 1 };
  const s = sheet(cells, { A1: { bold: true } });
  const clip = clipOf(s, area("A1", "A3"), true, "");
  const cut = [...cleared(s, clip.area).cells!];
  after(s, { cells: cut, looks: [["A1", undefined]] });
  const there = after(s, movedTo(s, clip, placeOf("F4")!));
  assert.deepEqual(there, { B1: "=SUM(F4:F5)", B2: "=SUM(A1:A9)", D1: 1, F4: 5, F5: 7, F6: "=F4+$F$5+D1" });
  assert.deepEqual([...s.looks], [["F4", { bold: true }]]);
  // Overlapping where it was, and the cut undone before it's pasted.
  const t = sheet(cells);
  assert.deepEqual(after(t, movedTo(t, clip, placeOf("A2")!)), { A2: 5, A3: 7, A4: "=A2+$A$3+D1", B1: "=SUM(A2:A3)", B2: "=SUM(A1:A9)", D1: 1 });
});

test("what's frozen goes along with rows and columns put in and taken out", () => {
  const s = readSheet({ frozen: { rows: 3, cols: 1, other: 4 } });
  const after = (axis: "row" | "col", at: number, count: number, keep: number[] = []) => {
    const l = { axis, at, count, keep };
    return Object.fromEntries(only(movedIn(bookOf(s), MAIN, l))!.frozen!);
  };
  assert.deepEqual([...s.frozen], [["rows", 3], ["cols", 1]]);
  assert.deepEqual(after("row", 1, 2), { rows: 5 });
  assert.deepEqual(after("row", 3, 2), { rows: 3 }, "after the last of them");
  assert.deepEqual(after("row", 2, -4), { rows: 2 });
  assert.deepEqual(after("row", 0, -3, [1]), { rows: 1 }, "a hidden one stays");
  assert.deepEqual(after("row", 0, -5), { rows: undefined });
  assert.deepEqual(after("col", 0, 1), { cols: 2 });
  assert.deepEqual([...readSheet({ frozen: { rows: 0, cols: "2" } }).frozen], []);
  assert.deepEqual([...readSheet({ frozen: { rows: 1e9, cols: 1.5 } }).frozen], [["rows", ROWS - 1]]);
});

test("what's used in a block is found the same in a few cells as in many", () => {
  const { cells } = sheet({ A1: 1, B2: 2, A3: 3, C9: 4 });
  const few = (a: string, b = a, hidden?: ReadonlySet<number>) => usedIn(cells, area(a, b), hidden).sort();
  assert.deepEqual(few("B2"), ["B2"]);
  assert.deepEqual(few("B3"), []);
  assert.deepEqual(few("A1", "A3"), ["A1", "A3"]);
  assert.deepEqual(few("A1", "A3", new Set([2])), ["A1"]);
  assert.deepEqual(few("A1", `C${ROWS}`), ["A1", "A3", "B2", "C9"]);
  assert.deepEqual(few("A1", `C${ROWS}`, new Set([0, 8])), ["A3", "B2"]);
});
