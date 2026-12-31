import assert from "node:assert/strict";
import { test } from "node:test";
import { FIRST_PEN, markFrom, penOf, restyled } from "../src/marks.ts";

const small = { blob: "ab".repeat(32), w: 800, h: 600, turn: 0 };
const large = { ...small, w: 2800, h: 2100 };
const drag = [[100, 100], [200, 160]] as const;

test("a mark is as heavy on a picture twice as fine", () => {
  const [a, b] = [small, large].map((p) => markFrom("arrow", drag, FIRST_PEN, false, 1, p)!);
  assert.equal(a!.arrow, "end");
  assert.equal(b!.strokeWidth, a!.strokeWidth! * 2);
});

test("a click makes words, and nothing else a shape", () => {
  const click = [[100, 100], [101, 100]] as const;
  assert.equal(markFrom("text", click, FIRST_PEN, false, 1, small)!.kind, "text");
  for (const t of ["rect", "ellipse", "blur", "line", "arrow"] as const) assert.equal(markFrom(t, click, FIRST_PEN, false, 1, small), null, t);
});

test("a blur is only its box", () => {
  const { id: _, ...blur } = markFrom("blur", drag, FIRST_PEN, false, 1, small)!;
  assert.deepEqual(blur, { kind: "rect", x: 100, y: 100, w: 100, h: 60, blur: true });
});

test("each mark says what pen would draw it, and takes another's look", () => {
  const pen = { color: "#1971c2", size: 2, filled: true };
  for (const t of ["rect", "ellipse", "arrow", "highlighter", "text"] as const) {
    const m = markFrom(t, drag, pen, false, 1, large)!;
    const filled = t === "rect" || t === "ellipse";
    // Words have no fill to go by, so they leave the pen's be.
    assert.deepEqual(penOf(m, pen, large), { ...pen, filled: t === "text" ? true : filled }, t);
    const next = restyled(m, { color: "#000000", size: 0, filled: false }, large);
    assert.deepEqual(penOf(next, FIRST_PEN, large), { color: "#000000", size: 0, filled: false }, t);
  }
});

test("a filled shape stays filled in its new colour", () => {
  const m = markFrom("rect", drag, { ...FIRST_PEN, filled: true }, false, 1, small)!;
  assert.equal(restyled(m, { color: "#000000" }, small).fill, "#000000");
});
