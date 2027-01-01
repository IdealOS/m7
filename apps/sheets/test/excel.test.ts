import assert from "node:assert/strict";
import { test } from "node:test";

import { bookOf } from "../src/book.ts";
import { Calc, type Cell } from "../src/calc.ts";
import { fromExcel as bookFrom, missing, toExcel } from "../src/excel.ts";
import { type Chart, empty } from "../src/sheet.ts";

/** The only sheet of the workbook with `given` in it. */
const fromExcel = (given: Record<string, unknown>) => {
  const { book, answers } = bookFrom({ sheets: [{ name: "Sheet 1", ...given }] });
  assert.equal(book.sheets.size, 1);
  return { sheet: book.sheets.get("main")!, answers };
};

const cells = (given: Record<string, unknown>): Record<string, unknown> => {
  const { sheet, answers } = fromExcel({ cells: given });
  return { ...Object.fromEntries(sheet.cells), answers };
};

test("cells come as they are, and text stays text", () => {
  assert.deepEqual(cells({ A1: { v: "Item" }, B1: { v: 12.5 }, C1: { v: true }, D1: { v: "=not a sum" }, E1: { v: "'quoted" }, F1: { v: "00417" }, ZZZ1: { v: 1 }, G1: 5 }), {
    A1: "Item", B1: 12.5, C1: true, D1: "'=not a sum", E1: "''quoted", F1: "00417", answers: 0,
  });
});

test("formulas are kept, and copies moved along", () => {
  const got = cells({ A1: { v: 2 }, A2: { v: 3 }, B1: { v: 4, f: "=A1*2" }, B2: { v: 6, of: "B1" }, C1: { v: 0.3, f: "=0.1+0.2" }, D1: { f: "=A1+1" } });
  assert.deepEqual([got["B1"], got["B2"], got["C1"], got["D1"], got["answers"]], ["=A1*2", "=A2*2", "=0.1+0.2", "=A1+1", 0]);
});

test("a formula that isn't the same here is its answer, and those that use it are still formulas", () => {
  const got = cells({
    A1: { v: 7, f: "=NOSUCH(3)" },
    A2: { v: 9, f: "=Other!B2" },
    A3: { v: 16, f: "=A1+A2" },
    A4: { v: "#DIV/0!", f: "=1/0" },
    A5: { v: "#DIV/0!", f: "=A4+1" },
    A6: { v: 0, f: "=1+1" },
    A7: { v: 46000, f: "=TODAY()" },
  });
  assert.deepEqual(got, { A1: 7, A2: 9, A3: "=A1+A2", A4: "=1/0", A5: "=A4+1", A6: 0, A7: "=TODAY()", answers: 3 });
  const { sheet } = fromExcel({ cells: { A1: { v: 7, f: "=NOSUCH(3)" }, A2: { v: 8, f: "=A1+1" } } });
  assert.equal(Calc.one(sheet.cells).value("A2"), 8);
});

test("looks and widths come too, and bad ones don't", () => {
  const { sheet } = fromExcel({ cells: {}, looks: { A1: { bold: true, fill: "#223962" }, B1: { color: "red" } }, widths: { B: 145, C: 9000 } });
  assert.deepEqual([[...sheet.looks], [...sheet.widths]], [[["A1", { bold: true, fill: "#223962" }]], [["B", 145], ["C", 800]]]);
});

test("what isn't here is said", () => {
  assert.equal(missing({}, 0), "");
  assert.equal(missing({ left_out: { sheet: 2, picture: 1, comment: 3 } }, 0), "Left out of this copy: 2 sheets, 1 picture and 3 comments.");
  assert.equal(missing({ left_out: { hidden: 1 } }, 0), "A hidden sheet isn't hidden here.");
  assert.equal(missing({ left_out: { merged: 1 } }, 2), "Merged cells are separate. 2 formulas that would come out differently here are only their answers.");
});

test("a sheet goes out with its answers, and comes back the same", () => {
  const sheet = {
    cells: new Map<string, Cell>([["A1", 2], ["A2", "'=text"], ["A3", true], ["B1", "=A1*2"], ["B2", "=1/0"], ["B3", "=Z9"], ["B4", "''quoted"]]),
    looks: new Map([["A1", { bold: true, format: "money", symbol: "£", places: 2 }]] as const),
    columns: new Map([["D", { bold: true as const }]]),
    widths: new Map([["B", 140]]),
    heights: new Map([["2", 40]]),
    frozen: new Map([["rows", 3]]),
    merged: new Map([["A1", "C1"]]), charts: new Map(),
  };
  const calc = Calc.one(sheet.cells);
  const out = toExcel(bookOf(sheet), (n) => calc.value(n));
  const [first] = out["sheets"] as Record<string, unknown>[];
  assert.deepEqual(first!["cells"], {
    A1: { v: 2 }, A2: { v: "=text" }, A3: { v: true }, B1: { v: 4, f: "=A1*2" }, B2: { v: "#DIV/0!", f: "=1/0" }, B3: { v: 0, f: "=Z9" }, B4: { v: "'quoted" },
  });
  assert.deepEqual(fromExcel(first!), { sheet, answers: 0 });

  // Text Sheets shows in white says so, for programs that wouldn't.
  const looks = new Map([["A1", { fill: "#223962" }], ["B1", { fill: "#ffe08a" }], ["C1", { fill: "#223962", color: "#ffcc00" }]]);
  assert.deepEqual((toExcel(bookOf({ cells: new Map(), looks, columns: new Map(), widths: new Map(), heights: new Map(), frozen: new Map(), merged: new Map(), charts: new Map() }), () => null)["sheets"] as Record<string, unknown>[])[0]!["looks"], {
    A1: { fill: "#223962", color: "#ffffff" }, B1: { fill: "#ffe08a" }, C1: { fill: "#223962", color: "#ffcc00" },
  });
});

test("sheets come in with the formulas between them, and go out the same", () => {
  const sheets = [
    { name: "Costs", cells: { A1: { v: 2 }, A2: { v: 9, f: "=NOSUCH(1)" } } },
    { name: "Bob's", cells: { A1: { v: 4, f: "=Costs!A1*2" }, A2: { v: 9, f: "=COSTS!A2" }, A3: { v: 11, f: "=SUM(Costs!A:A)" }, A4: { v: 5, f: "=SUM(Costs:Last!A1)" }, A5: { v: 3, f: "=Lost!A1" } } },
    { name: "Last", cells: { A1: { v: 8, f: "='Bob''s'!A1*2" }, A2: { v: 16, of: "A1" } } },
  ];
  const { book, answers } = bookFrom({ sheets });
  const got = [...book.sheets.values()].map((s) => Object.fromEntries(s.cells));
  assert.deepEqual([...book.tabs.values()].map((t) => t.name), ["Costs", "Bob's", "Last"]);
  // A2 of the last would be twice 9, which isn't what Excel had.
  assert.deepEqual(got, [{ A1: 2, A2: 9 }, { A1: "=Costs!A1*2", A2: "=COSTS!A2", A3: "=SUM(Costs!A:A)", A4: 5, A5: 3 }, { A1: "='Bob''s'!A1*2", A2: 16 }]);
  assert.equal(answers, 4);
  const calc = new Calc(book.sheets, (n) => [...book.tabs].find(([, t]) => t.name.toLowerCase() === n.toLowerCase())?.[0]);
  assert.deepEqual(bookFrom(toExcel(book, (n, id) => calc.value(n, id))), { book, answers: 0, charts: 0 });
});

test("a file read before there were several sheets still opens", () => {
  const { book } = bookFrom({ name: "Budget", cells: { A1: { v: 1 } }, looks: {}, widths: {}, left_out: {} });
  assert.deepEqual([...book.tabs], [["main", { name: "Budget", order: 0 }]]);
});

test("charts go out as their cells, and come back the same", () => {
  const cells = new Map<string, Cell>([["A3", "Item"], ["B3", "From"], ["C3", "Sold"], ["D3", "Cost"], ["E3", "Share"], ["A4", "Nails"], ["B4", "Dale"], ["C4", 3], ["D4", "=C4*2"], ["E4", 0.4], ["A5", "Paint"], ["B5", "Dale"], ["C5", 5], ["D5", 7], ["E5", 0.5], ["A6", "Glue"], ["C6", 1], ["D6", 2], ["E6", 0.1]]);
  const looks = new Map([["E4", { format: "percent" }], ["E5", { format: "percent" }], ["E6", { format: "percent" }]] as const);
  const at = { at: "G2", x: 12, y: 3, w: 400, h: 250 } as const;
  const charts = new Map<string, Chart>([["x001", { kind: "column", of: "A3:D5", ...at }], ["x002", { kind: "pie", of: "A3:C5", ...at, title: "Sold" }], ["x003", { kind: "line", of: "C4:C5", ...at, title: "" }]]);
  const sheet = { ...empty(), cells, looks: new Map(looks), charts };
  const calc = Calc.one(cells);
  const out = toExcel(bookOf(sheet), (n) => calc.value(n));
  const [first] = out["sheets"] as Record<string, Record<string, unknown>[]>[];
  assert.deepEqual(first!["charts"]![0], {
    kind: "column", names: "A4:A5", series: [{ name: "C3", values: "C4:C5" }, { name: "D3", values: "D4:D5" }], from: { cell: "G2", x: 12, y: 3 }, size: [400, 250],
  });
  const back = bookFrom(out);
  assert.deepEqual([[...back.book.sheets.get("main")!.charts], back.charts], [[...charts], 0]);
  // With shares left out of it, it's of only what's in it.
  sheet.charts = new Map([["x001", { kind: "column", of: "A3:E6", ...at }]]);
  assert.equal(bookFrom(toExcel(bookOf(sheet), (n) => calc.value(n))).book.sheets.get("main")!.charts.get("x001")!.of, "A3:D6");
});

test("a file's chart that would be another here is left out, and said", () => {
  const cells = Object.fromEntries(["Month", "Jan", "Feb"].flatMap((name, i) => [[`A${i + 1}`, { v: name }], ...["B", "C", "D"].map((col, k) => [`${col}${i + 1}`, { v: i ? i * 10 + k : `Shop ${k}` }])]));
  const chart = (cols: string[], more = {}) => ({ kind: "line", names: "A2:A3", series: cols.map((c) => ({ name: `${c}1`, values: `${c}2:${c}3` })), from: { cell: "F2", x: 0, y: 5 }, to: { cell: "H12", x: 20, y: 9 }, ...more });
  const from = (c: unknown) => {
    const { book, charts } = bookFrom({ sheets: [{ name: "A", cells, charts: [c] }] });
    return [[...book.sheets.get("main")!.charts.values()][0] ?? null, charts] as const;
  };
  assert.deepEqual(from(chart(["B", "C"])), [{ kind: "line", of: "A1:C3", at: "F2", x: 0, y: 5, w: 2 * 96 + 20, h: 10 * 24 + 4 }, 0]);
  // Empty cells past its end are no matter.
  assert.equal(from(chart(["B"], { names: "A2:A9", series: [{ name: "B1", values: "B2:B9" }] }))[1], 0);
  assert.deepEqual(from(chart(["B", "D"])), [null, 1], "it'd have C too");
  assert.deepEqual(from(chart(["C"], { names: undefined, series: [{ name: "B1", values: "C2:C3" }] })), [null, 1]);
  assert.deepEqual(from(chart(["B"], { names: "D2:D3" })), [null, 1]);
  for (const bad of [null, {}, chart([]), chart(["B"], { from: {} }), chart(["B"], { kind: "radar" }), chart(["B"], { names: "x" })]) assert.deepEqual(from(bad), [null, 1]);
  assert.equal(missing({ left_out: { chart: 1 } }, 0, 1), "Left out of this copy: 2 charts.");
});
