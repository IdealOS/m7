import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { edited, redo, selected, start, undo } from "../src/history.ts";
import { fromHtml, toHtml, toText } from "../src/html.ts";
import { changeTo, type Drawn, drawn, drawnLook, markers, ownOf } from "../src/mirror.ts";
import {
  asData, atLevel, crossed, dressed, edit, type Flowing, found, inStyle, intern, listTyped, lookFor, lookOver, merged, para, type Para, type Paras, pasted, patchFor, PICTURE, plain, PLAIN,
  readWriting, replaced, shiftOf, slice, splice, startOf, textOf, tidy, totalOf, wholeText, wordsIn,
} from "../src/model.ts";
import { lengthText, margined, onPaper, type Page, readLength, readPage, room, sheet, sized, unitFor, usual } from "../src/paper.ts";

const p = (text: string, more: Partial<Para> = {}): Para => para({ runs: text ? [{ text, look: PLAIN }] : [], ...more });
const bold = intern({ bold: true });
const picture = () => para({ picture: { blob: "b", w: 60, h: 40 }, runs: [{ text: PICTURE, look: PLAIN }] });
const ROOM = { w: 624, h: 864 };
const typed = (paras: Paras, at: number, insert: string, remove = 0) => edit(paras, { at, remove, insert }, lookFor(paras, at));
const runs = (x: Para) => x.runs.map((r) => [r.text, r.look.bold ?? false]);

test("the text area and the app make the same edit the same way", () => {
  // The compositor's flow.rs runs these too.
  type Side = { runs: [string, string][]; end?: string; align?: string; break?: boolean };
  const cases = JSON.parse(readFileSync(new URL("../../../crates/compositor/src/splices.json", import.meta.url), "utf8")) as { says: string; at: number; remove: number; insert: string; look: string; was: Side[]; now: Side[] }[];
  assert.ok(cases.length >= 10);
  for (const c of cases) {
    const read = (s: Side): Flowing<string> & { align?: string } => {
      const { runs, end, ...rest } = s;
      return { ...rest, runs: tidy(runs.map(([text, look]) => ({ text, look }))), end: end ?? runs.at(-1)?.[1] ?? "" };
    };
    const now = splice<string, Flowing<string> & { align?: string }>(c.was.map(read), c, c.look);
    assert.deepEqual(now.map((x) => ({ ...x, align: x.align ?? "left", break: x.break ?? false })), c.now.map(read).map((x) => ({ ...x, align: x.align ?? "left", break: x.break ?? false })), c.says);
  }
});

test("what was typed while a change was on its way goes where it was meant", () => {
  // flow.rs makes these too, the change having come after what was typed.
  type Case = { says: string; was: string[]; typed: [number, number, string][]; at: number; remove: number; insert: string[]; now: string };
  const cases = JSON.parse(readFileSync(new URL("../../../crates/compositor/src/crossings.json", import.meta.url), "utf8")) as Case[];
  for (const c of cases) {
    const was = c.was.map((t) => p(t));
    let now: Paras = was.toSpliced(c.at, c.remove, ...c.insert.map((t) => p(t)));
    let shift = shiftOf(startOf(was, c.at), c.was.slice(c.at, c.at + c.remove), c.insert);
    for (const [at, remove, insert] of c.typed) {
      let e = { at, remove, insert };
      if (shift) [e, shift] = crossed(e, shift);
      now = splice(now, e, PLAIN);
    }
    assert.equal(wholeText(now), c.now, c.says);
  }
});

test("return after a heading starts body text, and in one splits it", () => {
  const was = [p("Head", { style: "h1", align: "center" })];
  assert.deepEqual(typed(was, 4, "\n").map((x) => [x.style, x.align]), [["h1", "center"], ["body", undefined]]);
  assert.deepEqual(typed(was, 2, "\n").map((x) => [x.style, textOf(x)]), [["h1", "He"], ["h1", "ad"]]);
  const ids = typed(was, 2, "\n").map((x) => x.id);
  assert.equal(ids[0], was[0]!.id);
  assert.notEqual(ids[1], ids[0]);
});

test("a picture stays by itself, and goes with its character", () => {
  const was = [p("a"), picture(), p("b")];
  assert.equal(edit(was, { at: 1, remove: 1, insert: "" }, PLAIN), was, "the break beside it");
  const cut = edit(was, { at: 0, remove: 2, insert: "" }, PLAIN);
  assert.deepEqual(cut.map(textOf), [PICTURE, "b"]);
  const into = edit([p("abc"), picture()], { at: 2, remove: 2, insert: "" }, PLAIN);
  assert.deepEqual(into.map((x) => [textOf(x), x.picture !== undefined]), [["ab", false], [PICTURE, true]]);
  assert.ok(typed(was, 2, "", 1).every((x) => !x.picture));
  const two = edit([picture(), p("x"), picture()], { at: 1, remove: 3, insert: "" }, PLAIN);
  assert.deepEqual(two.map((x) => [textOf(x), x.picture !== undefined]), [[PICTURE, true], [PICTURE, true]]);
  const [before] = pasted([picture()], 0, 0, [p("t")]);
  assert.deepEqual(before.map(textOf), ["t", PICTURE]);
});

test("looks keep only what's unlike the style", () => {
  let now = dressed([p("one two")], 4, 7, { bold: true });
  assert.deepEqual(runs(now[0]!), [["one ", false], ["two", true]]);
  assert.equal(lookOver(now, 0, 7).bold, undefined, "some of it is");
  assert.equal(lookOver(now, 4, 7).bold, true);
  now = dressed(now, 0, 7, { bold: false });
  assert.deepEqual(now[0]!.runs, [{ text: "one two", look: PLAIN }]);
  const head = dressed([p("Head", { style: "h1" })], 0, 4, { bold: false });
  assert.deepEqual(head[0]!.runs[0]!.look, { bold: false });
  assert.deepEqual(inStyle(head[0]!, "body").runs[0]!.look, PLAIN, "all of it, so the style's");
});

test("what's typed back keeps the look it was given", () => {
  const look = intern({ bold: true, size: 20 });
  assert.equal(ownOf(JSON.parse(JSON.stringify(drawnLook("body", look)))), look);
});

test("only what differs is told", () => {
  const was = [p("a"), p("b"), p("c")];
  const has = drawn(was, ROOM);
  assert.equal(changeTo(has, drawn(was, ROOM)), null);
  const now = dressed(was, 2, 3, { bold: true });
  const change = changeTo(has, drawn(now, ROOM))!;
  assert.deepEqual([change.change.at, change.change.remove, change.change.insert.length], [1, 1, 1]);
  assert.equal(change.change.insert[0]!.runs![0]!.weight, "bold");
  // Typing needs nothing said: the text area made the same edit.
  const e = { at: 1, remove: 0, insert: "\n" };
  const mirror = splice(has, e, drawnLook("body", PLAIN)) as readonly Drawn[];
  assert.equal(changeTo(mirror, drawn(edit(was, e, PLAIN), ROOM)), null);
  // After a heading it does: what comes next is body text.
  const h = [p("H", { style: "h1" })];
  const m = splice(drawn(h, ROOM), e, drawnLook("h1", PLAIN)) as readonly Drawn[];
  assert.deepEqual([changeTo(m, drawn(edit(h, e, PLAIN), ROOM))!.change.at], [1]);
});

test("lists count by level, and on through what's deeper", () => {
  const n = (level = 0): Para => p("x", { list: "number", ...(level ? { level } : {}) });
  assert.deepEqual(markers([n(), n(), n(1), n(1), n(2), n(), p("no"), n()]), ["1.", "2.", "a.", "b.", "i.", "3.", "", "1."]);
  const on = (level = 0): Para => ({ ...n(level), goesOn: true });
  assert.deepEqual(markers([n(), n(), p("no"), on(), n(), p("no"), on(1), n(), p("no"), n()]), ["1.", "2.", "", "3.", "4.", "", "a.", "5.", "", "1."]);
  const kept = readWriting(asData([on(), { ...p("x"), goesOn: true }]));
  assert.deepEqual(kept.map((x) => x.goesOn), [true, undefined], "only a list's do");
  assert.deepEqual(markers([p("x", { list: "bullet" }), n()]), ["•", "1."]);
  assert.equal(atLevel(n(), -1).level, undefined);
  const list = listTyped([p("- ")], 2)!;
  assert.deepEqual([list[0]!.list, textOf(list[0]!)], ["bullet", ""]);
  assert.equal(listTyped([p("a - ")], 4), null);
});

test("pasting goes on the line, and more lines after it", () => {
  const [one, caret] = pasted([p("hello world")], 5, 5, [p(" big", { style: "h1" })]);
  assert.deepEqual([one.length, one[0]!.style, textOf(one[0]!), caret], [1, "body", "hello big world", 9]);
  const [two, at] = pasted([p("ab")], 1, 1, plain("x\ny"));
  assert.deepEqual([wholeText(two), at], ["ax\nyb", 4]);
  const [head] = pasted([p("")], 0, 0, [p("T", { style: "title" })]);
  assert.equal(head[0]!.style, "title");
  const [pic, after] = pasted([p("ab")], 1, 1, [picture()]);
  assert.deepEqual([pic.map(textOf), after], [["a", PICTURE, "b"], 4]);
  assert.deepEqual(new Set(pic.map((x) => x.id)).size, 3);
  const [over] = pasted([p("abc"), p("def")], 1, 5, []);
  assert.equal(wholeText(over), "aef");
});

test("characters count as one each, however they're stored", () => {
  const was = [p("a😀b"), p("c")];
  assert.equal(totalOf(was), 5);
  assert.equal(wholeText(typed(was, 2, "!")), "a😀!b\nc");
  assert.deepEqual(found(was, "B"), [[2, 3]]);
  assert.equal(wholeText(slice(was, 1, 4)), "😀b\n");
});

test("find, replace and count", () => {
  const was = [p("One fish, two fish."), p("Red-fish (blue) fish")];
  assert.equal(found(was, "FISH").length, 4);
  assert.deepEqual(found(was, "(blue)"), [[29, 35]]);
  assert.equal(wholeText(replaced(was, found(was, "fish"), "cat")), "One cat, two cat.\nRed-cat (blue) cat");
  assert.equal(wordsIn(was), 7);
});

test("it's kept as it was, and edits on two devices both stay", () => {
  const was: Paras = [p("a", { style: "title" }), p("b", { list: "bullet", level: 1 }), picture(), { ...p(""), end: bold }];
  const back = readWriting(JSON.parse(JSON.stringify(asData(was))));
  assert.deepEqual(back, was);
  assert.equal(patchFor(was, back), null);
  assert.equal(readWriting({}).length, 1);
  assert.deepEqual(readWriting({ blocks: { x: { style: "nope", runs: [{ text: "hi\n", size: 1e9, color: "url(x)" }], level: -4 } } }).map((x) => [x.style, x.runs[0]!.text, x.runs[0]!.look, x.level]), [["body", "hi ", { size: 75 }, undefined]]);

  const base = [p("one"), p("two"), p("three")];
  const mine = typed(base, 0, "My ");
  const added = p("new");
  const theirs = [...typed(base, 7, "!").slice(0, 2), added, base[2]!];
  assert.deepEqual(merged(base, mine, theirs).map(textOf), ["My one", "two!", "new", "three"]);
  const split = typed(mine, 6, "\n");
  assert.deepEqual(merged(base, split, theirs).map(textOf), ["My one", "", "two!", "new", "three"]);
  assert.deepEqual(merged(base, typed(base, 5, "?"), [base[0]!, base[2]!]).map(textOf), ["one", "t?wo", "three"], "changed here, so it stays");
  assert.deepEqual(Object.keys(patchFor(base, mine)!), ["blocks"]);
});

test("undo goes back a run at a time, with the caret", () => {
  const a = [p("")];
  let h = start(a);
  const step = (text: string, at: number) => (h = edited(h, { paras: [{ ...a[0]!, runs: [{ text, look: PLAIN }] }], placed: [], tables: {}, selection: [at, at] }, "type", at));
  step("h", 1);
  step("hi", 2);
  h = selected(h, { selection: [2, 2] });
  assert.equal(h.past.length, 1, "one run");
  h = selected(h, { selection: [0, 0] });
  step("yhi", 1);
  assert.equal(h.past.length, 2);
  h = undo(h);
  assert.deepEqual([wholeText(h.now.paras), h.now.selection], ["hi", [0, 0]]);
  assert.equal(wholeText(undo(h).now.paras), "");
  assert.equal(wholeText(redo(h).now.paras), "yhi");
});

test("HTML goes both ways", () => {
  const was = [p("Head", { style: "h2" }), dressed([p("a <b> c")], 2, 5, { bold: true })[0]!, p("x", { list: "bullet" }), p("y", { list: "number", level: 1 }), p("z", { list: "bullet" })];
  const html = toHtml(was);
  assert.equal(html, "<h2>Head</h2><p>a <b>&lt;b&gt;</b> c</p><ul><li>x<ol><li>y</li></ol></li><li>z</li></ul>");
  assert.deepEqual(fromHtml(html).paras.map(({ id: _, ...x }) => x), was.map(({ id: _, ...x }) => x));
  const read = fromHtml(`<style>p{}</style><!-- no --><div>One<br>two &amp; <span style="font-weight:700">three</span></div><script>alert(1)</script><blockquote><p>Q</p></blockquote><pre>a\n b</pre>`).paras;
  assert.deepEqual(read.map((x) => [x.style, textOf(x)]), [["body", "One"], ["body", "two & three"], ["quote", "Q"], ["code", "a"], ["code", " b"]]);
  assert.deepEqual(runs(read[1]!), [["two & ", false], ["three", true]]);
  assert.deepEqual(fromHtml("<img src=x onerror=alert(1)>").paras, []);
  assert.equal(toText(was.slice(2, 4), markers(was.slice(2, 4))), "• x\n  a. y");
});

test("paper turns, and has room for text", () => {
  assert.deepEqual(room(readPage(undefined)), { w: 624, h: 864 });
  const side = readPage({ paper: "a4", landscape: true, margins: "narrow", numbers: false });
  assert.deepEqual(sheet(side), { w: 1123, h: 794, margins: [48, 48, 48, 48], numbers: false, facing: false });
  assert.equal(readPage({ paper: "constructor" }).paper, "letter");
});

test("paper can be any size, with any margins", () => {
  const letter = readPage(undefined);
  const change = (p: Page, to: Partial<Page> | null) => readPage({ ...p, ...to });
  const own = change(letter, sized(letter, "w", 600));
  assert.deepEqual([own.paper, own.size], ["custom", { w: 600, h: 1056 }]);
  // Turned, what's across is still what's typed as across.
  const side = change({ ...own, landscape: true }, sized({ ...own, landscape: true }, "w", 900));
  assert.deepEqual([sheet(side).w, sheet(side).h, side.size], [900, 600, { w: 600, h: 900 }]);
  assert.equal(sized(letter, "h", 20), null);
  const margins = change(letter, margined(letter, 3, 150));
  assert.deepEqual(sheet(margins).margins, [96, 96, 96, 150]);
  assert.equal(margined(letter, 3, 500), null);
  // Saved and read back, and what isn't right is as it was before.
  assert.deepEqual(readPage(JSON.parse(JSON.stringify({ ...own, ...margined(own, 0, 0) }))), { ...own, margins: "custom", sides: [0, 96, 96, 96] });
  assert.equal(readPage({ paper: "custom", size: { w: 5, h: 700 } }).paper, "letter");
  assert.equal(readPage({ margins: "custom", sides: [1, 2, "3", 4] }).margins, "normal");
  // Small paper has room for text whatever its margins.
  assert.ok(room(readPage({ paper: "env10", margins: "wide" })).w > 75);
});

test("envelopes start sideways, and other paper turns back", () => {
  const env = { ...readPage(undefined), ...onPaper(readPage(undefined), "env10") };
  assert.deepEqual([sheet(env).w, sheet(env).h], [912, 396]);
  assert.equal(onPaper(env, "a4").landscape, false);
  assert.equal(onPaper(readPage({ landscape: true }), "a4").landscape, true);
  assert.deepEqual(onPaper(env, "custom").size, { w: 396, h: 912 });
});

test("lengths are in what's used there, or what's typed", () => {
  assert.deepEqual([usual("en-US").paper, usual("de-DE").paper, usual("zh-Hant-TW").paper, usual("en").paper], ["letter", "a4", "a4", "letter"]);
  assert.deepEqual([unitFor("en-CA"), unitFor("es-MX"), unitFor("fr-FR")], ["in", "cm", "cm"]);
  assert.deepEqual([lengthText(816, "in"), lengthText(794, "cm"), lengthText(96, "cm")], ["8.5in", "21cm", "2.5cm"]);
  assert.deepEqual([readLength("1", "in"), readLength("2,54 cm", "in"), readLength("25.4mm", "in"), readLength("72pt", "cm"), readLength('1"', "cm")], [96, 96, 96, 96, 96]);
  assert.deepEqual([readLength("", "in"), readLength("wide", "in"), readLength("-1", "in")], [null, null, null]);
});

test("a section has its own paper, from its first paragraph on", () => {
  const wide = readPage({ paper: "letter", landscape: true });
  const paras = [p("one"), p("two", { section: wide }), { ...picture(), picture: { blob: "b", w: 2000, h: 100 } }];
  // Kept, and read back.
  assert.deepEqual(readWriting(asData(paras))[1]!.section, wide);
  assert.deepEqual(readWriting(asData([p("a", { section: readPage({ paper: "nothing" }) })]))[0]!.section, readPage(undefined));
  // A picture in it has the room there is on that paper.
  const letter = readPage(undefined);
  const shown = drawn(paras, letter);
  assert.deepEqual([shown[1]!.section?.w, shown[2]!.picture?.w], [1056, 864]);
  assert.equal(drawn([paras[0]!, paras[2]!], letter)[1]!.picture?.w, 624);
  // Changing only that is a change of only that paragraph, and pages face each other all through.
  const next = paras.with(1, { ...paras[1]!, section: { ...wide, margins: "narrow" } });
  const { change, shift } = changeTo(shown, drawn(next, letter))!;
  assert.deepEqual([change.at, change.insert[0]!.section?.margins[0], shift], [1, 48, null]);
  assert.equal(drawn(paras, { ...letter, facing: true })[1]!.section?.facing, true);
});

test("a section's start stays one paragraph's", () => {
  const section = readPage({ paper: "a5" });
  const paras = [p("one"), p("two", { section })];
  const has = (all: Paras) => all.map((x) => x.section !== undefined);
  assert.deepEqual(has(typed(paras, 5, "\n")), [false, true, false]);
  assert.deepEqual(has(typed(paras, 3, "", 1)), [false]);
  assert.deepEqual(has(pasted(paras, 4, 7, [p("a"), p("b")])[0]), [false, true, false]);
});
