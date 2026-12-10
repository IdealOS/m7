// The Language section: the languages offered and how they read.

import assert from "node:assert/strict";
import { test } from "node:test";

import { DEFAULT_LANGUAGE, LANGUAGES, languageFrom, languageLabel, languageOf, languageOptions, samples } from "../src/language.ts";

test("languages read as their own names, then in English", () => {
  assert.equal(languageLabel("en-US"), "English (United States)");
  assert.equal(languageLabel("de-DE"), "Deutsch (Deutschland) — German (Germany)");
  assert.equal(languageLabel("xx-YY"), "xx-YY");
});

test("each label stands for its language, and tags are canonical and unique", () => {
  const tags = new Set<string>();
  for (const [tag] of LANGUAGES) {
    assert.equal(languageOf(languageLabel(tag)), tag);
    assert.deepEqual(Intl.getCanonicalLocales(tag), [tag]);
    assert.ok(!tags.has(tag), tag);
    tags.add(tag);
  }
  assert.ok(tags.has(DEFAULT_LANGUAGE));
});

test("the setting's value is a tag, or the default", () => {
  assert.equal(languageFrom("de-DE"), "de-DE");
  assert.equal(languageFrom(" fr-FR "), "fr-FR");
  for (const v of [undefined, null, "", 3, {}]) assert.equal(languageFrom(v), "en-US");
});

test("a language Settings doesn't offer is listed first", () => {
  assert.equal(languageOptions("de-DE").length, LANGUAGES.length);
  const options = languageOptions("ja-JP");
  assert.equal(options.length, LANGUAGES.length + 1);
  assert.equal(options[0], "ja-JP");
});

test("samples are formatted in the language", () => {
  const when = new Date(Date.UTC(2026, 2, 15, 13, 5));
  const de = samples("de-DE", when, "Europe/Berlin");
  assert.match(de.date, /^Sonntag, 15\. März 2026, 14:05$/);
  assert.equal(de.number, "1.234.567,89");
  assert.equal(samples("en-US", when, "UTC").number, "1,234,567.89");
});
