// Memory and per-call cost of an app that uses Intl: a date, a number, a plural,
// a list and a relative time in a few locales, and 1000 strings sorted with a
// Collator; then it stays up for intl-bench mem to read.
const now = Date.now;
function perCall(name, n, f) {
  const t0 = now();
  for (let i = 0; i < n; i++) f(i);
  console.log(`intl-bench: ${name}: ${(((now() - t0) * 1000) / n).toFixed(2)} us/call`);
}
const t0 = now();
const dtf = new Intl.DateTimeFormat("en-US", { dateStyle: "medium", timeStyle: "short", timeZone: "Europe/Paris" });
dtf.format(0);
console.log(`intl-bench: first touch + DateTimeFormat: ${now() - t0} ms`);
let words = [];
let seed = 7;
for (let i = 0; i < 1000; i++) {
  let w = "";
  for (let j = 0; j < 8; j++) {
    seed = (seed * 1103515245 + 12345) % 2147483648;
    w += "aäbcdeéfghijklmnoöpqrsßtuüvwxyzAÄBZ"[seed % 35];
  }
  words.push(w);
}
for (const l of ["en-US", "de-DE", "ja-JP", "ar-EG"]) {
  new Intl.DateTimeFormat(l, { dateStyle: "full", timeZone: "Asia/Tokyo" }).format(now());
  new Intl.NumberFormat(l, { style: "currency", currency: "EUR" }).format(1234.56);
  new Intl.PluralRules(l).select(3);
  new Intl.ListFormat(l).format(["a", "b", "c"]);
  new Intl.RelativeTimeFormat(l).format(-3, "day");
}
const coll = new Intl.Collator("de-DE");
const t1 = now();
words.sort(coll.compare);
console.log(`intl-bench: sort 1000 strings with Collator: ${now() - t1} ms`);
const nf = new Intl.NumberFormat("de-DE");
const pr = new Intl.PluralRules("en-US");
const rtf = new Intl.RelativeTimeFormat("en-US");
const lf = new Intl.ListFormat("en-US");
perCall("DateTimeFormat.format", 5000, (i) => dtf.format(i * 3600000));
perCall("NumberFormat.format", 5000, (i) => nf.format(i * 1.5));
perCall("PluralRules.select", 5000, (i) => pr.select(i));
perCall("RelativeTimeFormat.format", 5000, (i) => rtf.format(i, "day"));
perCall("ListFormat.format", 5000, () => lf.format(["a", "b", "c"]));
perCall("Collator.compare", 20000, (i) => coll.compare(words[i % 1000], words[(i + 1) % 1000]));
perCall("Date.toLocaleDateString()", 5000, (i) => new Date(i * 86400000).toLocaleDateString());
perCall("localeCompare()", 5000, (i) => words[i % 1000].localeCompare(words[(i + 1) % 1000]));
setTimeout(() => __idealos.exit(0), 10000);
