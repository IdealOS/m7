// Counts for people: "1 email", "2,000 emails". The number goes through
// Intl.NumberFormat and the word is picked with Intl.PluralRules, in the app's
// language, so code doesn't write `n === 1 ? "" : "s"` (which is only right in
// some languages, and not for 1.5).

const numbers = new Map<string, Intl.NumberFormat>();
const plurals = new Map<string, Intl.PluralRules>();

function kept<T>(cache: Map<string, T>, locale: string | undefined, make: () => T): T {
  const key = locale ?? "";
  let v = cache.get(key);
  if (v === undefined) {
    v = make();
    cache.set(key, v);
  }
  return v;
}

/** Whether `n` takes the singular word, in `locale` (the app's default without it). */
export function isOne(n: number, locale?: string): boolean {
  return kept(plurals, locale, () => new Intl.PluralRules(locale)).select(n) === "one";
}

/** `n` in the app's language: "2,000", or "2.000" in German. */
export function numberText(n: number, locale?: string): string {
  return kept(numbers, locale, () => new Intl.NumberFormat(locale)).format(n);
}

/** `n` and the word for it: countText(3, "email", "emails") is "3 emails". */
export function countText(n: number, one: string, other: string, locale?: string): string {
  return `${numberText(n, locale)} ${isOne(n, locale) ? one : other}`;
}
