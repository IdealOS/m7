// Memory and per-call cost of an app that uses Temporal: the first touch timed
// in-process, then common operations in a loop; then it stays up for
// intl-bench mem to read.
const now = Date.now;
function perCall(name, n, f) {
  const t0 = now();
  for (let i = 0; i < n; i++) f(i);
  console.log(`intl-bench: ${name}: ${(((now() - t0) * 1000) / n).toFixed(2)} us/call`);
}
const t0 = now();
const today = Temporal.Now.plainDateISO();
console.log(`intl-bench: first touch + Now.plainDateISO: ${now() - t0} ms`);
const t1 = now();
Temporal.ZonedDateTime.from("2026-03-15T13:45[Europe/Paris]");
console.log(`intl-bench: first ZonedDateTime (zone load): ${now() - t1} ms`);
const d = Temporal.PlainDate.from("2026-03-15");
const z = Temporal.ZonedDateTime.from("2026-03-15T13:45[America/New_York]");
const dur = Temporal.Duration.from({ days: 3, hours: 4 });
perCall("PlainDate.from(string)", 5000, () => Temporal.PlainDate.from("2026-03-15"));
perCall("PlainDate.add({days})", 5000, (i) => d.add({ days: i % 400 }));
perCall("PlainDate.until().days", 5000, (i) => d.until("2027-01-01").days);
perCall("PlainDate.compare", 5000, () => Temporal.PlainDate.compare(d, today));
perCall("PlainDate.equals", 5000, () => d.equals(today));
perCall("PlainDate.day (getter)", 50000, () => d.day);
perCall("PlainDate.toString", 5000, () => d.toString());
perCall("PlainDate.toLocaleString", 2000, () => d.toLocaleString("en-US"));
perCall("ZonedDateTime.add({hours})", 5000, (i) => z.add({ hours: i % 100 }));
perCall("ZonedDateTime.toString", 5000, () => z.toString());
perCall("ZonedDateTime.withTimeZone", 5000, () => z.withTimeZone("Asia/Tokyo"));
perCall("Duration.from(bag)", 5000, () => Temporal.Duration.from({ hours: 90 }));
perCall("Duration.total(minutes)", 5000, () => dur.total("minutes"));
perCall("Now.instant", 5000, () => Temporal.Now.instant());
perCall("for scale: new Date().getDate()", 5000, (i) => new Date(i * 86400000).getDate());
setTimeout(() => __idealos.exit(0), 10000);
