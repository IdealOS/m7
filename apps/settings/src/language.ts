// The Language section, apart from the widgets so it can be tested: the
// languages Settings offers, how each reads in the list, and a sample of how
// dates and numbers look in one.

/** The setting for the language apps format dates and numbers, and sort text,
 * in: a BCP 47 tag, such as "de-DE"; en-US without it (or with null). Apps
 * started after it changes get it as `LANG`. */
export const LANGUAGE_KEY = "language.locale";

/** The language without the setting. */
export const DEFAULT_LANGUAGE = "en-US";

/** A language Settings offers: its tag, its name in English, and in itself. */
export type Language = readonly [tag: string, english: string, native: string];

/** The languages Settings offers, by their English names. Only those the
 * system's font (Inter: Latin, Greek and Cyrillic) can show: dates in Arabic,
 * Hindi, Chinese, Japanese or Korean would need fonts it doesn't have yet. */
export const LANGUAGES: readonly Language[] = [
  ["cs-CZ", "Czech (Czechia)", "Čeština (Česko)"],
  ["da-DK", "Danish (Denmark)", "Dansk (Danmark)"],
  ["nl-NL", "Dutch (Netherlands)", "Nederlands (Nederland)"],
  ["en-AU", "English (Australia)", "English (Australia)"],
  ["en-CA", "English (Canada)", "English (Canada)"],
  ["en-GB", "English (United Kingdom)", "English (United Kingdom)"],
  ["en-US", "English (United States)", "English (United States)"],
  ["fi-FI", "Finnish (Finland)", "Suomi (Suomi)"],
  ["fr-CA", "French (Canada)", "Français (Canada)"],
  ["fr-FR", "French (France)", "Français (France)"],
  ["de-AT", "German (Austria)", "Deutsch (Österreich)"],
  ["de-DE", "German (Germany)", "Deutsch (Deutschland)"],
  ["de-CH", "German (Switzerland)", "Deutsch (Schweiz)"],
  ["el-GR", "Greek (Greece)", "Ελληνικά (Ελλάδα)"],
  ["it-IT", "Italian (Italy)", "Italiano (Italia)"],
  ["nb-NO", "Norwegian Bokmål (Norway)", "Norsk bokmål (Norge)"],
  ["pl-PL", "Polish (Poland)", "Polski (Polska)"],
  ["pt-BR", "Portuguese (Brazil)", "Português (Brasil)"],
  ["pt-PT", "Portuguese (Portugal)", "Português (Portugal)"],
  ["ru-RU", "Russian (Russia)", "Русский (Россия)"],
  ["es-MX", "Spanish (Mexico)", "Español (México)"],
  ["es-ES", "Spanish (Spain)", "Español (España)"],
  ["sv-SE", "Swedish (Sweden)", "Svenska (Sverige)"],
  ["tr-TR", "Turkish (Türkiye)", "Türkçe (Türkiye)"],
  ["uk-UA", "Ukrainian (Ukraine)", "Українська (Україна)"],
];

/** How a language reads in the list: "English (United States)", or its own
 * name then the English one, "Deutsch (Deutschland) — German (Germany)". A tag
 * Settings doesn't offer (set some other way) reads as itself. */
export function languageLabel(tag: string): string {
  const l = LANGUAGES.find(([t]) => t === tag);
  if (!l) return tag;
  const [, english, native] = l;
  return native === english ? english : `${native} — ${english}`;
}

/** The setting's value as a tag: a non-empty string, or the default. */
export function languageFrom(value: unknown): string {
  return typeof value === "string" && value.trim() !== "" ? value.trim() : DEFAULT_LANGUAGE;
}

/** The list's labels, the chosen one first if Settings doesn't offer it. */
export function languageOptions(chosen: string): string[] {
  const labels = LANGUAGES.map(([tag]) => languageLabel(tag));
  return LANGUAGES.some(([t]) => t === chosen) ? labels : [languageLabel(chosen), ...labels];
}

/** The tag a label in the list stands for. */
export function languageOf(label: string): string | undefined {
  return LANGUAGES.find(([tag]) => languageLabel(tag) === label)?.[0];
}

/** How a date and time, and a number, look in `tag`, at
 * `when`, in the time zone `zone` (the system's without it). */
export function samples(tag: string, when: Date, zone?: string): { date: string; number: string } {
  const tz = zone ? { timeZone: zone } : {};
  return {
    date: new Intl.DateTimeFormat(tag, { dateStyle: "full", ...tz }).format(when) +
      ", " +
      new Intl.DateTimeFormat(tag, { timeStyle: "short", ...tz }).format(when),
    number: new Intl.NumberFormat(tag).format(1234567.89),
  };
}
