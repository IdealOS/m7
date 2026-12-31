import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";
import { edit, para, type Para, type Paras, PLAIN } from "../src/model.ts";

const sdkUrl = new URL("../../../sdk/src/index.ts", import.meta.url).href;
registerHooks({ resolve: (specifier, context, next) => next(specifier === "moxonkit" ? sdkUrl : specifier, context) });
const { signal } = await import("moxonkit");
const { inChars, languageFor, languageName, moved, speller, wordIn } = await import("../src/spelling.ts");

const text = (t: string, id = t): Para => ({ ...para({ runs: [{ text: t, look: PLAIN }] }), id });
/** spelld, to which only these are wrong. Says what it was asked. */
function wrong(...bad: string[]) {
  const asked: string[][] = [];
  return {
    asked,
    check: async (_: string, texts: string[]) => {
      asked.push(texts);
      return texts.map((t) => [...t.matchAll(/\w+/g)].filter((m) => bad.includes(m[0])).map((m) => ({ start: m.index, end: m.index + m[0].length })));
    },
  };
}
const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));

test("places are in characters, however many units those take", () => {
  assert.deepEqual(inChars("\u{1F600} tset \u{1F600} tset", [{ start: 3, end: 7 }, { start: 11, end: 15 }]), [[2, 6], [9, 13]]);
});

test("marks move with a change, and those it touches go", () => {
  const marks = [[2, 9], [16, 20]] as const;
  assert.deepEqual(moved("I beleive you a tset", "So I beleive you a tset", [[2, 9]]), [[5, 12]]);
  assert.deepEqual(moved("I beleive you and tset it", "I beleive you or tset it", [[2, 9], [18, 22]]), [[2, 9], [17, 21]]);
  assert.deepEqual(moved("I beleive", "I beleives", [[2, 9]]), []);
  assert.deepEqual(moved("same", "same", marks), marks);
  assert.deepEqual(moved("tset", "", [[0, 4]]), []);
});

test("a document is checked once, and then only what changes", async () => {
  const [paras, setParas] = signal<Paras>([text("a tset"), text("fine"), text("tset two")]);
  const [ignored, setIgnored] = signal<ReadonlySet<string>>(new Set());
  const [language, setLanguage] = signal<string | null>("en-US");
  const service = wrong("tset", "Bob");
  const s = speller({ language, paras, ignored, check: service.check });
  assert.deepEqual(s.marks(paras()), []);
  await wait(20);
  assert.deepEqual(service.asked, [["a tset", "fine", "tset two"]]);
  assert.deepEqual(s.marks(paras()), [[2, 6], [12, 16]]);

  // Typed in, its marks and those after it move at once. It's asked about when typing stops.
  const now = edit(paras(), { at: 0, remove: 0, insert: "Now " }, PLAIN);
  setParas(now);
  assert.deepEqual(s.marks(now), [[6, 10], [16, 20]]);
  assert.equal(service.asked.length, 1);
  await wait(350);
  assert.deepEqual(service.asked[1], ["Now a tset"]);
  assert.deepEqual(s.marks(now), [[6, 10], [16, 20]]);

  setIgnored(new Set(["tset"]));
  assert.deepEqual(s.marks(now), []);
  setIgnored(new Set<string>());
  s.learned("tset");
  assert.deepEqual(s.marks(now), [], "before it's been checked again");
  setLanguage(null);
  assert.deepEqual(s.marks(now), []);
  s.stop();
});

test("a language there's no dictionary for says so, and asks no more", async () => {
  let asked = 0;
  const paras = [text("Hallo")];
  const s = speller({
    language: () => "de", paras: () => paras, ignored: () => new Set(),
    check: () => (asked++, Promise.reject(Object.assign(new Error("no"), { code: "no_language" }))),
  });
  await wait(20);
  assert.match(s.problem(), /no dictionary/);
  assert.equal(asked, 1);
  s.stop();
});

test("a language is the reader's own, or one for every place", () => {
  assert.equal(languageFor("en-US", ["en-US", "fr"]), "en-US");
  assert.equal(languageFor("fr-CA", ["en-US", "fr"]), "fr");
  assert.equal(languageFor("en-GB", ["en-US"]), null, "colour isn't a mistake there");
  assert.deepEqual(["en-US", "fr", "de-LU", "xx-US"].map(languageName), ["English (US)", "French", "German (LU)", "xx-US"]);
  assert.equal(wordIn("Quennable’s"), "Quennable");
});
