// Intl cases, run by tests/intl.rs in app-host (and by hand in Node, as a
// reference: `node -e 'eval(require("fs").readFileSync("tests/intl/cases.js","utf8")); console.log(JSON.stringify(intlCases(), null, 1))'`).
// Each value is what the expression gave; the test compares them with
// tests/intl/expected.json.
function intlCases() {
  const at = Date.UTC(2026, 2, 15, 14, 5, 9, 123); // Sun 15 Mar 2026 14:05:09.123 UTC
  const locales = ["en-US", "de-DE", "ja-JP", "ar-EG"];
  const out = {};
  const each = (name, f) => {
    for (const l of locales) {
      try {
        out[`${name} ${l}`] = f(l);
      } catch (e) {
        out[`${name} ${l}`] = `${e.name}: ${e.message}`;
      }
    }
  };
  const one = (name, f) => {
    try {
      out[name] = f();
    } catch (e) {
      out[name] = `${e.name}: ${e.message}`;
    }
  };

  // DateTimeFormat, in a zone with an offset (and summer time) of its own.
  const zone = "America/New_York";
  each("dtf numeric", (l) => new Intl.DateTimeFormat(l, { timeZone: zone }).format(at));
  each("dtf long", (l) =>
    new Intl.DateTimeFormat(l, { timeZone: zone, weekday: "long", year: "numeric", month: "long", day: "numeric" }).format(at));
  each("dtf time", (l) => new Intl.DateTimeFormat(l, { timeZone: "Asia/Kolkata", hour: "numeric", minute: "2-digit" }).format(at));
  each("dtf dateStyle medium", (l) => new Intl.DateTimeFormat(l, { timeZone: zone, dateStyle: "medium" }).format(at));
  each("dtf short date+time", (l) =>
    new Intl.DateTimeFormat(l, { timeZone: "Europe/Berlin", dateStyle: "short", timeStyle: "short" }).format(at));
  one("dtf hour12 false", () => new Intl.DateTimeFormat("en-US", { timeZone: zone, hour: "numeric", minute: "numeric", hour12: false }).format(at));
  one("dtf zone name", () =>
    new Intl.DateTimeFormat("en-US", { timeZone: zone, hour: "numeric", timeZoneName: "short" }).format(at));
  one("dtf longOffset", () =>
    [["UTC", 0], ["Asia/Kolkata", 0], ["Asia/Kathmandu", 0], ["America/Los_Angeles", 0], ["America/Los_Angeles", 6]]
      .map(([z, month]) =>
        new Intl.DateTimeFormat("en", { timeZone: z, timeZoneName: "longOffset" })
          .formatToParts(Date.UTC(2026, month, 1, 12))
          .find((p) => p.type === "timeZoneName").value)
      .join(" "));
  one("dtf parts", () =>
    new Intl.DateTimeFormat("en-US", { timeZone: zone, year: "numeric", month: "short", day: "numeric" })
      .formatToParts(at)
      .map((p) => `${p.type}=${p.value}`)
      .join("|"));
  one("dtf resolved", () => {
    const r = new Intl.DateTimeFormat("de-DE", { timeZone: "europe/paris", month: "long" }).resolvedOptions();
    return [r.locale, r.timeZone, r.month].join(" ");
  });
  one("dtf bad zone", () => new Intl.DateTimeFormat("en", { timeZone: "Mars/Olympus" }).format(at));
  one("dtf winter vs summer", () => {
    const f = new Intl.DateTimeFormat("en-GB", { timeZone: "Europe/London", hour: "2-digit", minute: "2-digit" });
    return [f.format(Date.UTC(2026, 0, 1, 12)), f.format(Date.UTC(2026, 6, 1, 12))].join(" ");
  });

  // Date.prototype.toLocale*String.
  each("toLocaleDateString", (l) => new Date(at).toLocaleDateString(l, { timeZone: zone }));
  each("toLocaleTimeString", (l) => new Date(at).toLocaleTimeString(l, { timeZone: "Asia/Tokyo" }));
  each("toLocaleString", (l) => new Date(at).toLocaleString(l, { timeZone: "UTC" }));

  // NumberFormat and Number.prototype.toLocaleString.
  each("nf", (l) => new Intl.NumberFormat(l).format(-1234567.891));
  each("nf percent", (l) => new Intl.NumberFormat(l, { style: "percent" }).format(0.256));
  each("nf currency EUR", (l) => new Intl.NumberFormat(l, { style: "currency", currency: "EUR" }).format(1234.5));
  each("nf currency JPY", (l) => new Intl.NumberFormat(l, { style: "currency", currency: "JPY" }).format(1234.5));
  each("toLocaleString number", (l) => (1234567.891).toLocaleString(l));
  one("nf digits", () =>
    new Intl.NumberFormat("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 2 }).format(3.14159));
  one("nf significant", () => new Intl.NumberFormat("en-US", { maximumSignificantDigits: 3 }).format(123456));
  one("nf no grouping", () => new Intl.NumberFormat("en-US", { useGrouping: false }).format(1234567));
  one("nf sign always", () => new Intl.NumberFormat("en-US", { signDisplay: "always" }).format(5));
  one("nf min integer", () => new Intl.NumberFormat("en-US", { minimumIntegerDigits: 3 }).format(7));
  one("nf big", () => new Intl.NumberFormat("en-US").format(1e21));
  one("nf small", () => new Intl.NumberFormat("en-US", { maximumFractionDigits: 10 }).format(1.5e-7));
  one("nf nan", () => new Intl.NumberFormat("en-US").format(NaN));
  one("nf parts", () =>
    new Intl.NumberFormat("de-DE")
      .formatToParts(-1234.5)
      .map((p) => `${p.type}=${p.value}`)
      .join("|"));

  // PluralRules.
  each("plural 0 1 2 5 11 1.5", (l) => {
    const p = new Intl.PluralRules(l);
    return [0, 1, 2, 5, 11, 1.5].map((n) => p.select(n)).join(" ");
  });
  one("plural ordinal en", () => {
    const p = new Intl.PluralRules("en-US", { type: "ordinal" });
    return [1, 2, 3, 4, 11, 21, 22, 103].map((n) => p.select(n)).join(" ");
  });
  each("plural categories", (l) => new Intl.PluralRules(l).resolvedOptions().pluralCategories.join(" "));

  // Collator and String.prototype.localeCompare.
  const words = ["zebra", "Äpfel", "apple", "Zürich", "äb", "10", "9", "école", "Eagle"];
  each("collator sort", (l) => [...words].sort(new Intl.Collator(l).compare).join(" "));
  one("collator sv", () => ["ö", "z", "a", "å", "ä"].sort(new Intl.Collator("sv").compare).join(" "));
  one("collator numeric", () => ["10", "9", "1", "100"].sort(new Intl.Collator("en", { numeric: true }).compare).join(" "));
  one("collator base", () => new Intl.Collator("en", { sensitivity: "base" }).compare("a", "Á"));
  one("collator accent", () => new Intl.Collator("en", { sensitivity: "accent" }).compare("a", "Á"));
  one("localeCompare", () => ["b", "a", "B", "ä", "A"].sort((x, y) => x.localeCompare(y, "de")).join(" "));
  one("localeCompare default", () => "a".localeCompare("B"));

  // RelativeTimeFormat.
  each("rtf", (l) => {
    const r = new Intl.RelativeTimeFormat(l);
    return [r.format(-1, "day"), r.format(3, "hours"), r.format(-2, "month")].join(" | ");
  });
  each("rtf auto", (l) => {
    const r = new Intl.RelativeTimeFormat(l, { numeric: "auto" });
    return [r.format(-1, "day"), r.format(1, "day"), r.format(0, "year")].join(" | ");
  });
  one("rtf short", () => new Intl.RelativeTimeFormat("en", { style: "short" }).format(-5, "minute"));
  one("rtf parts", () =>
    new Intl.RelativeTimeFormat("en")
      .formatToParts(1234, "day")
      .map((p) => `${p.type}=${p.value}${p.unit ? `@${p.unit}` : ""}`)
      .join("|"));
  one("rtf bad unit", () => new Intl.RelativeTimeFormat("en").format(1, "fortnight"));

  // ListFormat.
  const items = ["Motorcycle", "Bus", "Car"];
  each("list and", (l) => new Intl.ListFormat(l).format(items));
  each("list or", (l) => new Intl.ListFormat(l, { type: "disjunction" }).format(items));
  one("list short unit", () => new Intl.ListFormat("en", { style: "short", type: "unit" }).format(items));
  one("list two", () => new Intl.ListFormat("en").format(["A", "B"]));
  one("list parts", () =>
    new Intl.ListFormat("en")
      .formatToParts(["A", "B", "C"])
      .map((p) => `${p.type}=${p.value}`)
      .join("|"));

  // Locales.
  one("canonical", () => Intl.getCanonicalLocales(["EN-us", "de-de"]).join(" "));
  one("bad locale", () => new Intl.NumberFormat("not a locale!").format(1));
  one("toStringTag", () => Object.prototype.toString.call(Intl));
  return out;
}
