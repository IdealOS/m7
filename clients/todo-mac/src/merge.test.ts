import { describe, expect, it } from "vitest";
import { changes, charsOf, displayed, firstChange, merge, retyped } from "./merge.ts";
import type { Chars, Hunk } from "./merge.ts";

const applied = (a: Chars, hunks: Hunk[]) =>
  [...hunks]
    .reverse()
    .reduce((t, h) => [...t.slice(0, h.at), ...h.insert, ...t.slice(h.at + h.del)], [...a])
    .join("");

/** `text` with "|" where the caret is, merged; the result has one too. */
function merged(base: string, mine: string, theirs: string): string {
  const caret = charsOf(mine.split("|")[0]).length;
  const m = merge(charsOf(base), charsOf(mine.replace("|", "")), charsOf(theirs), [caret]);
  return m.chars.slice(0, m.carets[0]).join("") + "|" + m.chars.slice(m.carets[0]).join("");
}

/** The same made-up numbers every run. */
function dice(seed: number) {
  let s = seed;
  return (n: number) => {
    s = (s * 1103515245 + 12345) % 2147483648;
    return Math.floor((s / 2147483648) * n);
  };
}

describe("changes", () => {
  it("finds what turns one text into another, whatever they are", () => {
    const roll = dice(7);
    const letters = ["a", "b", "c", "\n", "\r\n", "🧦"];
    const text = () => Array.from({ length: roll(24) }, () => letters[roll(letters.length)]);
    for (let i = 0; i < 2000; i++) {
      const [a, b] = [text(), text()];
      expect(applied(a, changes(a, b))).toBe(b.join(""));
      // Sent one at a time, they get there too.
      let now: Chars = a;
      for (let h = firstChange(now, b); h; h = firstChange(now, b)) now = charsOf(applied(now, [h]));
      expect(now.join("")).toBe(b.join(""));
    }
  });

  it("sees passages added far apart as separate changes, however long", () => {
    const middle = "The middle stays.\n";
    const long = "New line of text.\n".repeat(100);
    const found = changes(charsOf(`a\n${middle}b\n`), charsOf(`${long}a\n${middle}${long}b\n`));
    expect(found.map((h) => [h.del, h.insert.length])).toEqual([
      [0, long.length],
      [0, long.length],
    ]);
  });
});

describe("merge", () => {
  it("keeps both sides' changes", () => {
    expect(merged("one two three", "one 2| three", "one two three four")).toBe("one 2| three four");
    expect(merged("one two three", "one two three|", "two three")).toBe("two three|");
  });

  it("keeps the caret by the text it was next to", () => {
    expect(merged("Dear Sam,\nBye", "Dear Sam,| hi\nBye", "🌊 Dear Sam,\nBye now")).toBe("🌊 Dear Sam,| hi\nBye now");
    // Text added right at the caret goes after it.
    expect(merged("ab", "a|b", "aXb")).toBe("a|Xb");
    expect(merged("ab", "|ab", "Xab")).toBe("|Xab");
    // The text it was in is gone.
    expect(merged("one two, three", "one tw|o, three", "one, three")).toBe("one|, three");
  });

  it("is the other side's text when nothing changed here, and this one's when nothing did there", () => {
    const roll = dice(11);
    const text = () => Array.from({ length: roll(20) }, () => "ab\n🧦"[roll(3)] ?? "a");
    for (let i = 0; i < 1000; i++) {
      const [a, b] = [text(), text()];
      expect(merge(a, a, b).chars).toEqual(b);
      expect(merge(a, b, a).chars).toEqual(b);
      const all = merge(a, b, a, [...Array(b.length + 1).keys()]).carets;
      expect(all).toEqual([...Array(b.length + 1).keys()]);
    }
  });
});

describe("a text with Windows line breaks", () => {
  it("keeps them where it wasn't typed in", () => {
    const chars = charsOf("one\r\ntwo\r\n");
    expect(displayed(chars)).toBe("one\ntwo\n");
    expect(retyped(chars, "one\ntwo!\n").join("")).toBe("one\r\ntwo!\r\n");
  });
});
