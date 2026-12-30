// Spelling, through the `spell` service (it needs the `service:spell` grant):
// where the misspelled words in a text are, and what they may have been meant
// to be. The text stays on the device, and isn't kept.
//
//   const [wrong] = await spelling.check("en-US", ["I beleive you"]);
//   const word = "I beleive you".slice(wrong[0].start, wrong[0].end);
//   await spelling.suggest("en-US", word);   // ["believe", …]

import { request } from "./bus.ts";
import type {
  Misspelling,
  SpellCheckResult,
  SpellLanguagesResult,
  SpellSuggestResult,
  SpellWordsResult,
} from "./protocol.ts";

export type { Misspelling };

/** The languages that can be checked, as tags such as `en-US`. */
export async function languages(): Promise<string[]> {
  return (await request<SpellLanguagesResult>("spell", "languages", {})).languages;
}

/** Where the misspelled words are in each of `texts` (paragraphs, say), in
 * `language`. Positions are for `slice`. Fails with the code `no_language` if
 * there's no dictionary for it. */
export async function check(language: string, texts: string[]): Promise<Misspelling[][]> {
  return (await request<SpellCheckResult>("spell", "check", { language, texts })).misspellings;
}

/** What `word` may have been meant to be, likeliest first. It can take a
 * moment, so ask when they're wanted and not for every misspelled word. */
export async function suggest(language: string, word: string): Promise<string[]> {
  return (await request<SpellSuggestResult>("spell", "suggest", { language, word })).suggestions;
}

/** Add a word to the person's own, which are right in every language. */
export async function learn(word: string): Promise<void> {
  await request("spell", "learn", { word });
}

/** Take a word out of the person's own. */
export async function forget(word: string): Promise<void> {
  await request("spell", "forget", { word });
}

/** The person's own words, in alphabetical order. */
export async function words(): Promise<string[]> {
  return (await request<SpellWordsResult>("spell", "words", {})).words;
}
