import assert from "node:assert/strict";
import { test } from "node:test";
import { edited, joined, start, undo } from "../src/history.ts";
import { drawn, markers } from "../src/mirror.ts";
import { asData, edit, lookFor, para, type Para, type Paras, pasted, patchFor, place, PLAIN, readWriting, startOf, textOf, wholeText } from "../src/model.ts";
import { type Changed, columnAdded, columnsRemoved, held, mergedTables, readTables, resized, restyled, rowAdded, rowsRemoved, tabbed, type Tabled, tableAdded, tableRemoved, tablesPatch, used, whole } from "../src/tables.ts";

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
