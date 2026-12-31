import assert from "node:assert/strict";
import { test } from "node:test";

import type { Doc } from "moxonkit";
import { appName, appNames, clipboardOf, clipOf, history, isCurrent, matching, pictureText, sizeText, subtitle, title } from "../src/clips.ts";

const doc = (id: string, created: number, data: Record<string, unknown>): Doc => ({ id, type: "Clip", created, updated: created, data });
const blob = "ab".repeat(32);

test("a clip document becomes an item; an empty one is left out", () => {
  const c = clipOf(doc("a", 5, { text: "hi", app: "org.moxon-os.mail", truncated: true }));
  assert.deepEqual(c, { ids: ["a"], copied: 5, text: "hi", app: "org.moxon-os.mail", truncated: true });
  const p = clipOf(doc("b", 6, { text: "", image: { $blob: blob }, mime: "image/jpeg", width: 4, height: 3 }));
  assert.deepEqual(p?.image, { blob, mime: "image/jpeg", width: 4, height: 3 });
  assert.equal(clipOf(doc("c", 7, { text: "" })), null);
  assert.equal(clipOf(doc("d", 8, {})), null);
});

test("history is newest first, with the same thing copied twice shown once", () => {
  const items = history([
    doc("old", 1, { text: "same" }),
    doc("mid", 2, { text: "other" }),
    doc("new", 3, { text: "same" }),
  ]);
  assert.deepEqual(
    items.map((c) => [c.text, c.ids, c.copied]),
    [
      ["same", ["new", "old"], 3],
      ["other", ["mid"], 2],
    ],
  );
  // Same text with another picture is another item.
  const two = history([doc("a", 1, { text: "x" }), doc("b", 2, { text: "x", image: { $blob: blob } })]);
  assert.equal(two.length, 2);
});

test("search wants every word, in any case", () => {
  const items = history([doc("a", 1, { text: "Hello World" }), doc("b", 2, { text: "hello there" }), doc("c", 3, { text: "", image: { $blob: blob } })]);
  assert.deepEqual(matching(items, "  HELLO world ").map((c) => c.ids[0]), ["a"]);
  assert.deepEqual(matching(items, "picture").map((c) => c.ids[0]), ["c"]);
  assert.equal(matching(items, "").length, 3);
});

test("a row's title is the first line with something on it", () => {
  const c = (data: Record<string, unknown>) => clipOf(doc("a", 1, data))!;
  assert.equal(title(c({ text: "\n  \n  First line  \nsecond" })), "First line");
  assert.equal(title(c({ text: "x".repeat(250) })), `${"x".repeat(200)}…`);
  assert.equal(title(c({ text: "", image: { $blob: blob }, width: 640, height: 480 })), "Picture, 640 × 480");
  assert.equal(title(c({ text: "", html: "<b>hi</b>" })), "Styled text");
  assert.equal(pictureText(c({ text: "", image: { $blob: blob } })), "Picture");
});

test("a row's subtitle says where, what and when", () => {
  const names = appNames([
    { id: "1", type: "App", created: 0, updated: 0, data: { id: "org.moxon-os.mail", name: "Mail" } },
    { id: "2", type: "App", created: 0, updated: 0, data: { id: "broken" } },
  ]);
  assert.deepEqual([...names], [["org.moxon-os.mail", "Mail"]]);
  const c = (data: Record<string, unknown>) => clipOf(doc("a", 1, data))!;
  assert.equal(subtitle(c({ text: "a", app: "org.moxon-os.mail" }), names, "now"), "Mail · now");
  assert.equal(subtitle(c({ text: "a", app: "org.x.unknown", html: "<p>a</p>" }), names, "2 min. ago"), "Unknown · Styled text · 2 min. ago");
  assert.equal(subtitle(c({ text: "a cat", image: { $blob: blob } }), names, "now"), "Picture · now");
  assert.equal(subtitle(c({ text: "a" }), names, "now"), "now");
});

test("sizes count characters, and lines when there's more than one", () => {
  const c = (text: string) => clipOf(doc("a", 1, { text }))!;
  assert.equal(sizeText(c("é"), "en-US"), "1 character");
  assert.equal(sizeText(c("ab\ncd"), "en-US"), "2 lines, 5 characters");
  assert.equal(sizeText(c("a".repeat(1234)), "en-US"), "1,234 characters");
  assert.equal(sizeText(c("a".repeat(1234)), "de-DE"), "1.234 characters", "the number in the app's language");
});

test("an item goes back on the clipboard in all its forms, and is marked when it's there", () => {
  const c = clipOf(doc("a", 1, { text: "A cat", html: "<b>A cat</b>", image: { $blob: blob }, mime: "image/png", width: 2, height: 2, doc: "d1", app: "x" }))!;
  const item = clipboardOf(c);
  assert.deepEqual(item, { text: "A cat", html: "<b>A cat</b>", image: { blob, mime: "image/png", width: 2, height: 2 }, doc: "d1" });
  assert.ok(isCurrent(c, item));
  assert.ok(!isCurrent(c, { text: "A cat" }));
  assert.ok(!isCurrent(c, null));
});

test("an app with no name known is named from its id", () => {
  assert.equal(appName("org.moxon-os.reader", new Map()), "Reader");
  assert.equal(appName("org.moxon-os.reader", new Map([["org.moxon-os.reader", "Books"]])), "Books");
  assert.equal(appName("conn.", new Map()), "conn.");
});

test("files copied in Files are kept, shown as files and copied again", () => {
  const blob = "ab".repeat(32);
  const d = { id: "c1", type: "Clip", created: 5, updated: 5, data: { text: "plan.pdf", app: "org.moxon-os.files", files: [{ name: "plan.pdf", type: "application/pdf", size: 13, blob: { $blob: blob } }, { bad: true }] } } as unknown as Doc;
  const c = clipOf(d)!;
  assert.deepEqual(c.files, [{ name: "plan.pdf", mime: "application/pdf", size: 13, blob }]);
  assert.equal(subtitle(c, new Map([["org.moxon-os.files", "Files"]]), "now"), "Files · File · now");
  assert.deepEqual(clipboardOf(c).files, c.files);
});
