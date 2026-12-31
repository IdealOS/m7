import assert from "node:assert/strict";
import { test } from "node:test";

import { Calc } from "../src/calc.ts";
import { csvRows, fileName, fromCsv, toCsv } from "../src/csv.ts";
import { shown } from "../src/sheet.ts";

const cells = (text: string) => Object.fromEntries(fromCsv(text).sheet.cells);
/** What each cell of a file shows, once it's in a sheet. */
const shows = (text: string) => {
  const { sheet } = fromCsv(text);
  const calc = new Calc(sheet.cells);
  return Object.fromEntries([...sheet.cells.keys()].map((n) => [n, shown(calc.value(n), sheet.looks.get(n))]));
};

test("a file's rows, with quotes, lines in cells, and any line ending", () => {
  assert.deepEqual(csvRows('a,"b, ""c""",d\r\n1,"two\nlines",3\r\n'), [["a", 'b, "c"', "d"], ["1", "two\nlines", "3"]]);
  assert.deepEqual(csvRows("a,b\rc,\r,d"), [["a", "b"], ["c", ""], ["", "d"]]);
  assert.deepEqual(csvRows("a,b\nc,"), [["a", "b"], ["c", ""]]);
  assert.deepEqual(csvRows("a\n\nb\n"), [["a"], [""], ["b"]], "an empty line is a row");
  assert.deepEqual(csvRows('a,"never closed\nb,c'), [["a", "never closed\nb,c"]]);
  assert.deepEqual(csvRows('5" pipe,2\n'), [['5" pipe', "2"]]);
  assert.deepEqual([csvRows(""), csvRows("\ufeff")], [[], []]);
});

test("what's between the cells is found out", () => {
  assert.deepEqual(csvRows("a\tb, c\n1\t2\n"), [["a", "b, c"], ["1", "2"]]);
  assert.deepEqual(csvRows("name;price\ntea;1,50\n"), [["name", "price"], ["tea", "1,50"]]);
  assert.deepEqual(csvRows("a|b\n1|2\n"), [["a", "b"], ["1", "2"]]);
  assert.deepEqual(csvRows("sep=;\r\na,b;c\r\n"), [["a,b", "c"]]);
  assert.deepEqual(csvRows("a,b,c\n1,2\n"), [["a", "b", "c"], ["1", "2"]], "rows needn't be as long");
  assert.deepEqual(csvRows("just one; not two\nsecond\n"), [["just one", " not two"], ["second"]]);
  assert.deepEqual(csvRows("one\ntwo\n"), [["one"], ["two"]]);
});

test("cells are numbers, money, dates and formulas, as if typed", () => {
  assert.deepEqual(cells("12,-3.5,hello,TRUE,\n"), { A1: 12, B1: -3.5, C1: "hello", D1: true });
  assert.deepEqual(shows('£4.50,"1,234",12.5%,2026-03-21,=A1*2\n'), { A1: "£4.50", B1: "1,234", C1: "12.5%", D1: "2026-03-21", E1: "9" });
  assert.deepEqual(cells("=== Notes ===,'tis,=\n"), { A1: "'=== Notes ===", B1: "''tis", C1: "'=" }, "text that only starts like a formula is text");
  assert.deepEqual(shows("=== Notes ===,'tis\n"), { A1: "=== Notes ===", B1: "'tis" });
});

test("digits that name something aren't numbers", () => {
  const names = ["00123", "+447700900123", "4111111111111111", "12E4", "0151 496 0000"];
  assert.deepEqual(Object.values(cells(`${names.join(",")}\n`)), names);
  assert.deepEqual(Object.values(cells("0,0.5,-0.25,1.5E+10\n")), [0, 0.5, -0.25, 1.5e10]);
});

test("numbers and dates of other countries are read their way", () => {
  assert.deepEqual(cells("a;1,5;1.234,56\n"), { A1: "a", B1: 1.5, C1: 1234.56 });
  assert.deepEqual(cells('"1,500";2\n'), { A1: 1500, B1: 2 }, "it may be a thousand and a half");
  assert.deepEqual(cells("a;1,5;2.5\n"), { A1: "a", B1: "1,5", C1: 2.5 }, "or it can't be told");
  assert.deepEqual(shows("03/04/2026\n25/12/2026\n"), { A1: "2026-04-03", A2: "2026-12-25" });
  assert.deepEqual(shows("03/04/2026\n12/25/2026\n"), { A1: "2026-03-04", A2: "2026-12-25" });
});

test("what there's no room for is counted, and long text gets a wider column", () => {
  const long = fromCsv("x\n".repeat(10_003));
  assert.deepEqual([long.rows, long.cols, long.sheet.cells.size], [3, 0, 10_000]);
  assert.equal(fromCsv(`${"x,".repeat(299)}x\n`).cols, 44);
  const { widths } = fromCsv(`ab,${"word ".repeat(5)},${"word ".repeat(100)}\n`).sheet;
  assert.deepEqual(Object.fromEntries(widths), { B: 196, C: 320 });
});

test("a sheet is saved as what it comes to, and opens again the same", () => {
  const file = 'Item,Cost,Share,When\r\n"Boards, cedar",11.5,50%,2026-03-21\r\n"5"" pipe",11.5,50%,2026-03-22\r\n';
  const save = (text: string) => {
    const { sheet } = fromCsv(text);
    const calc = new Calc(sheet.cells);
    return toCsv(sheet, (n) => calc.value(n));
  };
  assert.equal(save(file), file);
  assert.equal(save("0.1,0.2,=A1+B1,=1/0\n"), "0.1,0.2,0.3,#DIV/0!\r\n");
  assert.equal(save(",,\n,b\n"), ",\r\n,b\r\n", "rows and columns stay where they were");
  assert.equal(save("Café,£4.50\n"), "\ufeffCafé,4.5\r\n", "Excel is told it's UTF-8");
  assert.equal(save("00123,=== x,'tis\n"), "00123,=== x,'tis\r\n");
  assert.equal(save(""), "");
});

test("a file's name is one a drive takes", () => {
  assert.equal(fileName("Garden budget"), "Garden budget.csv");
  assert.equal(fileName(" ../a/b: c?.csv"), "-a-b- c-.csv");
  assert.equal(fileName("..."), "Untitled.csv");
});
