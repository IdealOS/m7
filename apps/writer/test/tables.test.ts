import assert from "node:assert/strict";
import { test } from "node:test";
import { edited, joined, start, undo } from "../src/history.ts";
import { fromHtml, fromTabs, toHtml, toText } from "../src/html.ts";
import { drawn, markers } from "../src/mirror.ts";
import { asData, edit, lookFor, para, type Para, type Paras, pasted, patchFor, place, PLAIN, readWriting, slice, startOf, textOf, wholeText } from "../src/model.ts";
import { type Changed, columnAdded, columnsRemoved, held, lifted, mergedTables, put, readTables, resized, restyled, rowAdded, rowsRemoved, tabbed, type Tabled, tableAdded, tableRemoved, tablesPatch, used, whole } from "../src/tables.ts";

const p = (text: string, more: Partial<Para> = {}): Para => para({ runs: text ? [{ text, look: PLAIN }] : [], ...more });
const c = (row: string, column: string, text: string, more: Partial<Para> = {}): Para => p(text, { cell: { table: "t", row, column }, ...more });
const tables = { t: { columns: [{ id: "a", w: 1 }, { id: "b", w: 2 }] } };
const small = (): Tabled => ({ paras: [p("before"), c("1", "a", "one"), c("1", "b", "two"), c("2", "a", "three"), c("2", "b", "four"), c("2", "b", "five"), p("after")], tables });
const texts = (x: Paras) => x.map(textOf);
const at = (x: Paras, text: string) => startOf(x, texts(x).indexOf(text));
/** Each row's cells, and that it's whole. */
const grid = (x: Tabled): string[][] => {
  assert.equal(whole(x.paras, x.tables), x.paras);
  const rows = new Map<string, Map<string, string>>();
  for (const q of x.paras) {
    if (!q.cell) continue;
    const row = rows.get(q.cell.row) ?? rows.set(q.cell.row, new Map()).get(q.cell.row)!;
    const was = row.get(q.cell.column);
    row.set(q.cell.column, was === undefined ? textOf(q) : `${was}/${textOf(q)}`);
  }
  return [...rows.values()].map((r) => [...r.values()]);
};
const held1 = (x: Tabled, text: string) => held(x.paras, at(x.paras, text), at(x.paras, text))!;
const caret = (x: Changed) => place(x.paras, x.to[0])[0];

test("a new table goes after the paragraph the caret is in, with somewhere to type after it", () => {
  const made = tableAdded({ paras: [p("words")], tables: {} }, 3, 3, 2)!;
  assert.deepEqual(grid(made), [["", ""], ["", ""], ["", ""]]);
  assert.deepEqual([made.paras.length, made.paras.at(-1)!.cell, caret(made)], [8, undefined, 1]);
  const head = edit(made.paras, { at: made.to[0], remove: 0, insert: "Name" }, lookFor(made.paras, made.to[0]));
  assert.equal(head[1]!.runs[0]!.look.bold, true, "its heading is bold");
  const before = tableAdded({ paras: [p("a"), p("b")], tables: {} }, 2, 1, 1)!;
  assert.deepEqual(texts(before.paras), ["a", "", "b"]);
  assert.equal(before.paras[1]!.cell !== undefined, true);
  const small1 = small();
  assert.equal(tableAdded(small1, at(small1.paras, "two"), 2, 2), null, "none in a table");
  assert.equal(tableAdded({ paras: [p("")], tables: {} }, 0, 500, 5), null, "none too large");
});

test("rows and columns are added beside the caret's and taken out", () => {
  const s = small();
  const under = rowAdded(s, held1(s, "two"), true)!;
  assert.deepEqual(grid(under), [["one", "two"], ["", ""], ["three", "four/five"]]);
  assert.equal(under.paras[caret(under)]!.cell!.column, "b");
  assert.deepEqual(grid(rowAdded(s, held1(s, "one"), false)!)[0], ["", ""]);
  const right = columnAdded(s, held1(s, "one"), true)!;
  assert.deepEqual(grid(right), [["one", "", "two"], ["three", "", "four/five"]]);
  assert.deepEqual(right.tables.t!.columns.map((x) => x.w), [1, 1, 2]);
  assert.deepEqual(grid(columnAdded(s, held1(s, "two"), false)!), [["one", "", "two"], ["three", "", "four/five"]]);
  const less = rowsRemoved(s, held1(s, "one"));
  assert.deepEqual(grid(less), [["three", "four/five"]]);
  assert.equal(textOf(less.paras[caret(less)]!), "three");
  const narrow = columnsRemoved(s, held1(s, "five"));
  assert.deepEqual(grid(narrow), [["one"], ["three"]]);
  // The last of either takes the table with it.
  const all = held(s.paras, at(s.paras, "one"), at(s.paras, "five"))!;
  for (const gone of [rowsRemoved(s, all), columnsRemoved(s, all), tableRemoved(s, all)]) {
    assert.deepEqual([texts(gone.paras), gone.tables, caret(gone)], [["before", "after"], {}, 1]);
  }
});

test("a table's columns and looks change, all but its cells", () => {
  const wide = resized(tables, "t", [{ id: "a", w: 200 }, { id: "b", w: 424 }]);
  assert.deepEqual(wide.t!.columns.map((x) => x.w), [200, 424]);
  assert.equal(resized(tables, "t", [{ id: "a", w: 1 }]), tables, "it has other columns now");
  const plain = restyled(restyled(wide, "t", { head: true }), "t", { bare: true, even: true });
  assert.deepEqual(plain.t, { columns: [{ id: "a", w: 1 }, { id: "b", w: 1 }], head: true, bare: true });
  assert.deepEqual(restyled(plain, "t", { head: false, bare: false }).t, { columns: plain.t!.columns });
  assert.deepEqual(tablesPatch(plain, restyled(plain, "t", { bare: false })), { tables: { t: { bare: null, columns: plain.t!.columns, head: true } } });
});

test("tab goes to the next cell and selects it, and makes a row after the last", () => {
  const s = small();
  const next = tabbed(s, at(s.paras, "three"), 1)!;
  assert.deepEqual(next.to, [at(s.paras, "four"), at(s.paras, "five") + 4]);
  assert.deepEqual(tabbed(s, at(s.paras, "five") + 1, -1)!.to, [at(s.paras, "three"), at(s.paras, "three") + 5]);
  assert.equal(tabbed(s, at(s.paras, "one"), -1), null);
  assert.equal(tabbed(s, 0, 1), null);
  const more = tabbed(s, at(s.paras, "four"), 1)!;
  assert.deepEqual(grid(more).at(-1), ["", ""]);
  assert.equal(more.paras[caret(more)]!.cell!.column, "a");
});

test("an edit leaves cells apart, as the text area's does", () => {
  // The same cases as flow.rs's.
  const { paras } = small();
  const cut = (from: number, to: number, insert = "") => edit(paras, { at: from, remove: to - from, insert }, PLAIN);
  assert.deepEqual(texts(cut(at(paras, "two") + 2, at(paras, "four") + 3, "X")), ["before", "one", "twX", "", "r", "five", "after"]);
  assert.deepEqual(texts(cut(3, at(paras, "two"))), ["bef", "", "two", "three", "four", "five", "after"]);
  assert.deepEqual(texts(cut(at(paras, "five"), at(paras, "after") + 2)), ["before", "one", "two", "three", "four", "", "ter"]);
  const gone = cut(3, at(paras, "after") + 2, "-");
  assert.deepEqual([texts(gone), gone[0]!.cell], [["bef-ter"], undefined]);
  assert.deepEqual(texts(cut(0, wholeText(paras).length)), [""]);
  assert.equal(cut(at(paras, "two") - 1, at(paras, "two")), paras);
  assert.deepEqual(cut(at(paras, "two") + 1, at(paras, "two") + 1, "\n")[3]!.cell, paras[2]!.cell);
});

test("what's pasted in a cell stays in it", () => {
  const { paras } = small();
  const [now] = pasted(paras, at(paras, "two"), at(paras, "two") + 3, [p("x"), p("y", { break: true })]);
  assert.deepEqual(now.slice(2, 4).map((x) => [textOf(x), x.cell, x.break]), [["x", paras[2]!.cell, undefined], ["y", paras[2]!.cell, undefined]]);
  const [out] = pasted(paras, 0, 0, [paras[1]!, paras[2]!]);
  assert.ok(out.slice(0, 2).every((x) => !x.cell));
});

test("a table that comes in pieces is made whole, the same everywhere", () => {
  const bits = [p("before"), c("1", "b", "two"), p("between"), c("2", "a", "three"), c("1", "a", "one"), c("2", "gone", "typed"), p("other", { cell: { table: "none", row: "1", column: "a" } })];
  const [x, y] = [whole(bits, tables), whole(bits, tables)];
  assert.deepEqual(texts(x), ["before", "one", "two", "three", "typed", "between", "other"]);
  assert.deepEqual(grid({ paras: x, tables }), [["one", "two"], ["three", "typed"]]);
  assert.equal(x.at(-1)!.cell, undefined);
  const holes = [c("1", "a", "one"), c("2", "b", "four")];
  assert.deepEqual(whole(holes, tables).map((q) => q.id), whole(holes, tables).map((q) => q.id), "an empty cell's id is worked out");
  assert.deepEqual(whole(holes, tables).length, 5);
  assert.deepEqual(x.map((q) => q.id), y.map((q) => q.id));
});

test("a table is saved and read", () => {
  const s = small();
  const data = { ...asData(s.paras), ...tablesPatch({}, s.tables) };
  const back = JSON.parse(JSON.stringify(data)) as Record<string, unknown>;
  assert.deepEqual(grid({ paras: readWriting(back), tables: readTables(back.tables) }), grid(s));
  assert.equal(tablesPatch(s.tables, readTables(back.tables)), null);
  assert.deepEqual(tablesPatch({ t: { ...tables.t, head: true } }, tables), { tables: { t: { head: null, ...tables.t } } });
  assert.deepEqual(tablesPatch(tables, used([p("x")], tables)), { tables: { t: null } });
  assert.deepEqual(readTables({ a: { columns: [] }, b: 3, c: { columns: [{ id: "x", w: -1 }, { id: "x" }] } }), { c: { columns: [{ id: "x", w: 1 }] } });
});

test("what's typed in a cell that was missing is saved with its cell", () => {
  const raw = [c("1", "a", "one"), p("after")];
  const shown = whole(raw, tables);
  const now = edit(shown, { at: 4, remove: 0, insert: "x" }, PLAIN);
  const patch = patchFor(raw, now)!;
  assert.deepEqual((patch.blocks as Record<string, { cell: unknown }>)["t.1.b"]!.cell, { table: "t", row: "1", column: "b" });
  assert.equal((patch.order as string[])[1], "t.1.b");
});

test("a row added here and a column added there make a whole table, and undo keeps theirs", () => {
  const base = { ...small(), placed: [] };
  const mine = rowAdded(base, held1(base, "one"), true)!;
  const theirs = { ...base, ...columnAdded(base, held1(base, "two"), true)! };
  const h = edited(start(base.paras, [], undefined, base.tables), { ...mine, placed: [], selection: mine.to });
  const now = joined(h, base, theirs);
  assert.deepEqual(grid(now.now), [["one", "two", ""], ["", "", ""], ["three", "four/five", ""]]);
  assert.deepEqual(grid(undo(now).now), [["one", "two", ""], ["three", "four/five", ""]]);
  // Two columns at once, and one taken out.
  const [x, y] = [columnAdded(base, held1(base, "one"), true)!, columnsRemoved(base, held1(base, "two"))];
  assert.equal(mergedTables(base.tables, x.tables, y.tables).t!.columns.length, 2);
  assert.equal(mergedTables(base.tables, x.tables, theirs.tables).t!.columns.length, 4);
});

test("each cell has its own list, and the text area is told of cells", () => {
  const list = { list: "number" as const };
  assert.deepEqual(markers([c("1", "a", "x", list), c("1", "a", "y", list), c("1", "b", "z", list)]), ["1.", "2.", "1."]);
  const [first] = drawn([c("1", "a", "x")], { w: 600, h: 800 });
  assert.deepEqual(first!.cell, { table: "t", row: "1", column: "a" });
});

/** What `x` is, its table's cells in `[]`. */
const shape = (x: Tabled) => x.paras.map((q) => (q.cell ? `[${textOf(q)}]` : textOf(q)));

test("a web page's table is a table, and one that lays out a page isn't", () => {
  const got = fromHtml(`<p>Before</p><table><caption>Stock</caption><thead><tr><th>Name</th><th>Count</th></tr></thead>
    <tbody><tr><td>Nails</td><td><b>12</b></td></tr><tr><td><p>Screws</p><p>long</p></td><td></td></tr></tbody></table><p>After</p>`);
  assert.deepEqual(shape(got), ["Before", "Stock", "[Name]", "[Count]", "[Nails]", "[12]", "[Screws]", "[long]", "[]", "After"]);
  assert.equal(Object.values(got.tables)[0]!.head, true);
  assert.deepEqual([2, 3, 4, 5, 9].map((i) => got.paras[i]!.runs[0]!.look.bold), [true, true, undefined, true, undefined]);
  // Unclosed cells, and ones over several.
  const spans = fromHtml("<table><tr><td colspan=2>wide<td>c<tr><td rowspan=2>tall<td>x<td>y<tr><td>z<td>w</table>");
  assert.deepEqual(grid(spans.paras.length ? { ...spans, paras: [...spans.paras, p("")] } : spans), [["wide", "", "c"], ["tall", "x", "y"], ["", "z", "w"]]);
  const page = fromHtml("<table><tr><td>Menu</td><td><table><tr><td>a</td><td>b</td></tr></table></td></tr></table>");
  assert.deepEqual([Object.keys(page.tables).length, shape(page)], [1, ["Menu", "[a]", "[b]"]]);
  assert.deepEqual(shape(fromHtml("<table><tr><td>one</td></tr><tr><td>two</td></tr></table>")), ["one", "two"]);
  const huge = fromHtml(`<table><tr>${"<td>x</td>".repeat(30)}</tr></table>`);
  assert.deepEqual([huge.paras.length, huge.tables], [1, {}]);
  assert.deepEqual(shape(fromHtml("<table><tr><td> </td><td></td></tr></table>")), []);
});

test("a table copied as HTML or text comes back", () => {
  const s = { ...small(), tables: { t: { ...tables.t, head: true } } };
  const html = toHtml(s.paras, s.tables);
  const back = fromHtml(html);
  const right = fromHtml(toHtml(s.paras.map((q) => (textOf(q) === "two" ? { ...q, align: "right" as const } : q)), s.tables));
  assert.deepEqual(right.paras.filter((q) => q.align).map(textOf), ["two"]);
  assert.deepEqual(grid(back), grid(s));
  assert.equal(back.paras[1]!.runs[0]!.look.bold ?? false, false, "nothing's bold that wasn't");
  const [t] = Object.values(back.tables);
  assert.deepEqual([t!.head, Math.round(t!.columns[1]!.w / t!.columns[0]!.w)], [true, 2]);
  const text = toText(s.paras, []);
  assert.equal(text, "before\none\ttwo\nthree\tfour five\nafter");
  assert.deepEqual(shape(fromTabs("a\tb\r\nc\t\r\n")!), ["[a]", "[b]", "[c]", "[]"]);
  for (const not of ["a\tb", "a\tb\nc", "\tif x:\n\ty", "a\nb"]) assert.equal(fromTabs(not), null, not);
});

test("a table is pasted as one, or into the cells from the caret's on", () => {
  const s = small();
  const rows = lifted(slice(s.paras, at(s.paras, "one"), at(s.paras, "two") + 3), s.tables);
  assert.deepEqual(shape(rows), ["[one]", "[two]"]);
  const cell = lifted(slice(s.paras, at(s.paras, "four"), at(s.paras, "five") + 2), s.tables);
  assert.deepEqual([shape(cell), cell.tables], [["four", "fi"], {}]);

  // In a line: a table of its own, between its two halves.
  const mid = put(s, 3, 3, rows)!;
  assert.deepEqual(shape(mid).slice(0, 5), ["bef", "[one]", "[two]", "ore", "[one]"]);
  assert.equal(Object.keys(mid.tables).length, 2);
  assert.equal(new Set(mid.paras.map((q) => q.id)).size, mid.paras.length);
  assert.equal(textOf(mid.paras[caret(mid)]!), "ore");
  assert.equal(whole(mid.paras, mid.tables), mid.paras);
  // At the end, and at the very start, there's still somewhere to type on both sides.
  const end = put({ paras: [p("a")], tables: {} }, 1, 1, rows)!;
  assert.deepEqual(shape(end), ["a", "[one]", "[two]", ""]);
  assert.deepEqual(shape(put({ paras: [p("a")], tables: {} }, 0, 0, rows)!), ["", "[one]", "[two]", "a"]);
  assert.deepEqual(shape(put({ paras: [p("a")], tables: {} }, 0, 1, rows)!), ["", "[one]", "[two]", ""]);

  // In a cell, it fills those from there on, and there are more if it needs them.
  const bits = fromTabs("1\t2\n3\t4")!;
  const into = put(s, at(s.paras, "three"), at(s.paras, "three"), bits)!;
  assert.deepEqual(grid(into), [["one", "two"], ["1", "2"], ["3", "4"]]);
  assert.equal(textOf(into.paras[caret(into)]!), "4");
  assert.deepEqual(grid(put(s, at(s.paras, "two"), at(s.paras, "two"), bits)!), [["one", "1", "2"], ["three", "3", "4"]]);
  const wide = fromTabs(Array(2).fill(Array(20).fill("x").join("\t")).join("\n"))!;
  assert.equal(put(s, at(s.paras, "two"), at(s.paras, "two"), wide), null, "too wide");
  // Text with a table in it is only text in a cell.
  const both = put(s, at(s.paras, "one"), at(s.paras, "one") + 3, { paras: [p("x"), ...rows.paras], tables: s.tables })!;
  assert.deepEqual(grid(both)[0], ["x/one/two", "two"]);
  // Plain text goes in as it always did.
  assert.deepEqual(shape(put(s, 6, 6, { paras: [p("!")], tables: {} })!)[0], "before!");
});

test("what spreadsheets copy is a table, as wide as its columns were", () => {
  const sheets = fromHtml(`<meta charset='utf-8'><google-sheets-html-origin><style type="text/css"><!--td {border: 1px solid #ccc;}br {mso-data-placement:same-cell;}--></style>
    <table xmlns="http://www.w3.org/1999/xhtml" cellspacing="0" border="1" style="table-layout:fixed;width:0px" data-sheets-root="1"><colgroup><col width="100"/><col width="250"/></colgroup>
    <tbody><tr style="height:21px;"><td style="font-weight:bold;" data-sheets-value="{&quot;1&quot;:2}">Item</td><td>Cost</td></tr><tr><td>Rent</td><td style="text-align:right;">900</td></tr></tbody></table></google-sheets-html-origin>`);
  assert.deepEqual(shape(sheets), ["[Item]", "[Cost]", "[Rent]", "[900]"]);
  assert.equal(sheets.paras[0]!.runs[0]!.look.bold, true);
  assert.equal(sheets.paras[3]!.align, "right");
  assert.deepEqual(Object.values(sheets.tables)[0]!.columns.map((c) => c.w), [100, 250]);
  const excel = fromHtml(`<html xmlns:o="urn:x"><head><meta name=Generator content="Microsoft Excel 15"><style><!--table {mso-displayed-decimal-separator:"\\.";}--></style></head><body link="#0563C1">
    <table border=0 cellpadding=0 cellspacing=0 width=256 style='border-collapse:collapse;width:192pt'><!--StartFragment-->
    <col width=64 span=2 style='width:48pt'><col width=128 style='width:96pt'>
    <tr height=20><td height=20 class=xl65 width=64>a</td><td>b</td><td>c<o:p></o:p></td></tr><tr><td>d</td><td align=right>2</td><td></td></tr><!--EndFragment--></table></body></html>`);
  assert.deepEqual(shape(excel), ["[a]", "[b]", "[c]", "[d]", "[2]", "[]"]);
  assert.deepEqual(Object.values(excel.tables)[0]!.columns.map((c) => c.w), [64, 64, 128]);
  assert.equal(excel.paras[4]!.align, "right");
});
