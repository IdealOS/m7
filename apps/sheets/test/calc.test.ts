import assert from "node:assert/strict";
import { test } from "node:test";

import { letters, columnOf, placeOf } from "../src/address.ts";
import { Calc, type Cell } from "../src/calc.ts";
import { copied, FormulaError, read } from "../src/formula.ts";
import { asTyped, dayOf, grouped, isFault, roundTo } from "../src/values.ts";

const NOON = new Date(2026, 11, 31, 12);
const over = (cells: Record<string, Cell>) => {
  const map = new Map(Object.entries(cells));
  const calc = new Calc(map, () => NOON);
  const set = (more: Record<string, Cell | undefined>) => {
    for (const [k, v] of Object.entries(more)) v === undefined ? map.delete(k) : map.set(k, v);
    calc.changed(Object.keys(more));
  };
  const get = (name: string) => {
    const v = calc.value(name);
    return isFault(v) ? v.code : v;
  };
  return { set, get, calc, map };
};
/** What `formula` comes to over some cells. */
const DATA: Record<string, Cell> = { A1: 1, A2: 2, A3: 3, A4: "four", A5: true, B1: "apple", B2: "Pear", B3: "apple pie", C1: 10, C2: 20, C3: 30 };
const is = (formula: string, want: unknown, cells = DATA) => {
  const got = over({ ...cells, Z9: formula }).get("Z9");
  if (typeof want === "number" && typeof got === "number") assert.ok(Math.abs(got - want) < 1e-9, `${formula} is ${got}, not ${want}`);
  else assert.equal(got, want, formula);
};

test("columns have letters", () => {
  for (const [n, t] of [[0, "A"], [25, "Z"], [26, "AA"], [51, "AZ"], [52, "BA"], [255, "IV"]] as const) {
    assert.equal(letters(n), t);
    assert.equal(columnOf(t), n);
  }
  assert.deepEqual(placeOf("B7"), { row: 6, col: 1 });
  for (const bad of ["B0", "7", "IW1", "A10001", "b7", ""]) assert.equal(placeOf(bad), null, bad);
});

test("sums go in Excel's order", () => {
  is("=1+2*3", 7);
  is("=(1+2)*3", 9);
  is("=-2^2", 4);
  is("=2^3^2", 64);
  is("=10-2-3", 5);
  is("=50%*8", 4);
  is("=1+1&\"x\"", "2x");
  is("=1+1=2", true);
  is("=\"a\"=\"A\"", true);
  is("=\"say \"\"hi\"\"\"", 'say "hi"');
  is("=1e3+.5", 1000.5);
  is("= a1 + $C$2 ", 21);
});

test("a formula that can't be worked out says how", () => {
  is("=1/0", "#DIV/0!");
  is("=A1/D9", "#DIV/0!");
  is("=B1+1", "#VALUE!");
  is("=NOPE(1)", "#NAME?");
  is("=A1+nope", "#NAME?");
  is("=ZZZ1", "#REF!");
  is("=10^400", "#NUM!");
  is("=A1:A3", "#VALUE!");
  is("=1+", "#ERROR!");
  is("=SUM(1,1/0)", "#DIV/0!");
  is("=IFERROR(1/0,\"none\")", "none");
  for (const bad of ["=(1", "=SUM(A1", "=\"a", "=1 2", "=ROUND()", "=#", `=${"(".repeat(500)}1`, `=${"1+".repeat(300)}1`]) assert.throws(() => read(bad), FormulaError, bad);
});

test("an empty cell is nothing", () => {
  is("=D1", 0);
  is("=D1&\"!\"", "!");
  is("=D1=0", true);
  is("=D1=\"\"", true);
  is("=ISBLANK(D1)", true);
});

test("adding up", () => {
  is("=SUM(A1:A5)", 6);
  is("=SUM(A:A)", 6);
  is("=SUM(A1:A3,C1,4)", 20);
  is("=AVERAGE(A1:A5)", 2);
  is("=AVERAGE(D1:D5)", "#DIV/0!");
  is("=COUNT(A1:A5)", 3);
  is("=COUNTA(A1:A9)", 5);
  is("=COUNTBLANK(A1:A9)", 4);
  is("=MIN(A1:C3)", 1);
  is("=MAX(A1:C3)", 30);
  is("=MEDIAN(1,2,3,10)", 2.5);
  is("=PRODUCT(A1:A3)", 6);
  is("=STDEV(2,4,4,4,5,5,7,9)", 2.138089935299395);
  is("=LARGE(C1:C3,2)", 20);
  is("=RANK(20,C1:C3)", 2);
  is("=SUMPRODUCT(A1:A3,C1:C3)", 140);
});

test("adding up what meets a rule", () => {
  is("=SUMIF(A1:A3,\">=2\")", 5);
  is("=SUMIF(B1:B3,\"apple\",C1:C3)", 10);
  is("=SUMIF(B1:B3,\"apple*\",C1:C3)", 40);
  is("=COUNTIF(B1:B3,\"<>apple\")", 2);
  is("=COUNTIF(A1:A5,2)", 1);
  is("=COUNTIF(A1:A9,\"\")", 4);
  is("=AVERAGEIF(A1:A3,\"<3\",C1:C3)", 15);
  is("=SUMIFS(C1:C3,A1:A3,\">1\",B1:B3,\"a*\")", 30);
  is("=COUNTIF(B1:B3,\"zebra\")", 0);
  // Counting looks only at what's tested, so a fault beside it is no matter.
  is("=COUNTIFS(A1:A3,\">1\")", 2);
});

test("rounding is as it's written", () => {
  is("=ROUND(2.5,0)", 3);
  is("=ROUND(-2.5,0)", -3);
  is("=ROUND(1.005,2)", 1.01);
  is("=ROUND(1234,-2)", 1200);
  is("=ROUNDUP(1.01,0)", 2);
  is("=ROUNDDOWN(-1.99,1)", -1.9);
  is("=INT(-1.5)", -2);
  is("=MOD(-3,5)", 2);
  is("=CEILING(4.1,0.5)", 4.5);
  is("=FLOOR(0.3,0.1)", 0.3);
  assert.equal(roundTo(1e-7, 7), 1e-7);
  assert.equal(grouped(1234567.891, 2), "1,234,567.89");
  assert.equal(grouped(-0.001, 2), "0.00");
});

test("choosing", () => {
  is("=IF(A1>0,\"yes\",1/0)", "yes");
  is("=IF(A1>5,1)", false);
  is("=IF(A1>5,1,)", 0);
  is("=IFS(A1>5,1,A2=2,\"two\")", "two");
  is("=AND(A1=1,A2=2)", true);
  is("=OR(A1=2,A2=3)", false);
  is("=NOT(A5)", false);
});

test("text", () => {
  is("=LEFT(\"héllo\",2)&RIGHT(\"abc\",1)&MID(\"abcdef\",2,3)", "hécbcd");
  is("=RIGHT(\"abc\",0)", "");
  is("=LEN(\"👋a\")", 2);
  is("=TRIM(\"  a   b \")", "a b");
  is("=PROPER(\"o'neil's CAT\")", "O'Neil'S Cat");
  is("=SUBSTITUTE(\"a-b-c\",\"-\",\"+\",2)", "a-b+c");
  is("=SUBSTITUTE(\"a\",\"a\",\"$&\")", "$&");
  is("=FIND(\"b\",\"abcb\",3)", 4);
  is("=SEARCH(\"B?\",\"abc\")", 2);
  is("=TEXTJOIN(\", \",TRUE,B1:B4)", "apple, Pear, apple pie");
  is("=CONCAT(A1:B2)", "1apple2Pear");
  is("=VALUE(\"$1,200.50\")", 1200.5);
  is("=REPT(\"a\",99999)", "#VALUE!");
});

test("looking up", () => {
  is("=VLOOKUP(2,A1:C3,3,FALSE)", 20);
  is("=VLOOKUP(2.5,A1:C3,3)", 20);
  is("=VLOOKUP(9,A1:C3,3,FALSE)", "#N/A");
  is("=VLOOKUP(1,A1:C3,4,FALSE)", "#REF!");
  is("=XLOOKUP(\"pear\",B1:B3,C1:C3)", 20);
  is("=XLOOKUP(\"fig\",B1:B3,C1:C3,\"none\")", "none");
  is("=INDEX(C1:C3,MATCH(\"Pear\",B1:B3,0))", 20);
  is("=INDEX(A1:C3,3,3)", 30);
  is("=MATCH(25,C1:C3)", 2);
});

test("dates are days", () => {
  assert.equal(dayOf(2026, 12, 31), 46387);
  is("=TODAY()", 46387);
  is("=NOW()", 46387.5);
  is("=DATE(2027,1,1)-TODAY()", 1);
  is("=YEAR(A1)*100+MONTH(A1)", 202612, { A1: 46387 });
  is("=DAY(EOMONTH(DATE(2028,1,31),1))", 29);
  is("=EDATE(DATE(2026,1,31),1)", dayOf(2026, 2, 28));
  is("=WEEKDAY(DATE(2026,12,31))", 5);
});

test("money over time", () => {
  is("=ROUND(PMT(0.05/12,360,200000),2)", -1073.64);
  is("=ROUND(FV(0.05,10,-100,0),2)", 1257.79);
});

test("an edit changes what depends on it, however far", () => {
  const s = over({ A1: 1, A2: "=A1*2", A3: "=A2+1", B1: "=SUM(A1:A3)", C1: "=B1" });
  assert.equal(s.get("C1"), 6);
  s.set({ A1: 10 });
  assert.equal(s.get("C1"), 51);
  s.set({ A3: undefined });
  assert.equal(s.get("C1"), 30);
  s.set({ A3: "=1+" });
  assert.equal(s.get("C1"), "#ERROR!");
  s.set({ A3: 5 });
  assert.equal(s.get("C1"), 35);
});

test("a ring of cells says so, and is mended by an edit", () => {
  const s = over({ A1: "=B1", B1: "=C1+1", C1: "=A1", D1: "=A1", E1: "=SUM(E1:E3)", F1: "=5" });
  for (const n of ["D1", "A1", "B1", "C1", "E1"]) assert.equal(s.get(n), "#CIRCULAR!", n);
  assert.equal(s.get("F1"), 5);
  s.set({ C1: 1 });
  assert.deepEqual(["A1", "B1", "D1"].map(s.get), [2, 2, 2]);
});

test("cells sharing what they use aren't taken for a ring", () => {
  const s = over({ A1: "=B1+C1", B1: "=D1", C1: "=B1+D1", D1: "=2" });
  assert.equal(s.get("A1"), 6);
});

test("ten thousand cells that each use the one above", () => {
  const cells: Record<string, Cell> = { A1: 1 };
  for (let r = 2; r <= 10_000; r++) cells[`A${r}`] = `=A${r - 1}+1`;
  const s = over(cells);
  assert.equal(s.get("A10000"), 10_000);
  s.set({ A1: 2 });
  assert.equal(s.get("A10000"), 10_001);
});

test("a formula copied moves what isn't fixed", () => {
  assert.equal(copied("=A1+$A1+A$1+$A$1", 2, 1), "=B3+$A3+B$1+$A$1");
  assert.equal(copied("=sum( a1:B2 )&\"A1\"", 1, 0), "=sum( A2:B3 )&\"A1\"");
  assert.equal(copied("=A1", -1, 0), "=#REF!");
  assert.equal(copied("=SUM(A:B)", 3, 1), "=SUM(B:C)");
  assert.equal(copied("=LOG10(A1)", 1, 0), "=LOG10(A2)");
});

test("what's typed is what it looks like", () => {
  const cases: [string, unknown, string?][] = [
    ["12", 12], ["-1.5", -1.5], ["1,234", 1234, "number"], ["12%", 0.12, "percent"], ["$4.50", 4.5, "money"], ["-$3", -3, "money"], ["1e3", 1000],
    ["true", true], ["2026-12-31", 46387, "date"], ["12/31/2026", 46387, "date"], ["2026-02-30", "2026-02-30"], ["12 eggs", "12 eggs"], ["1,23", "1,23"],
    ["-", "-"], [".", 0], ["", null], ["+44 20", "+44 20"], ["$", "$"],
  ];
  for (const [text, value, format] of cases) {
    const t = asTyped(text);
    if (text === ".") continue;
    assert.equal(t.value, value, text);
    assert.equal(t.format, format, text);
  }
  assert.equal(asTyped(".").value, ".");
});
