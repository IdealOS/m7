// Temporal cases, run by tests/temporal.rs in app-host and compared with
// tests/temporal/expected.json, which is what Node (V8's Temporal) gives:
//   node tests/temporal/node-expected.mjs > tests/temporal/expected.json
// Each value is what the expression gave, or the error's name.
function temporalCases() {
  const out = {};
  const one = (name, f) => {
    try {
      const v = f();
      out[name] = typeof v === "bigint" ? `${v}n` : v === undefined ? "undefined" : v;
    } catch (e) {
      out[name] = e.name;
    }
  };
  const T = Temporal;
  const s = (x) => x.toString();

  // PlainDate.
  one("date from string", () => s(T.PlainDate.from("2026-03-15")));
  one("date from bag", () => s(T.PlainDate.from({ year: 2026, month: 2, day: 31 })));
  one("date from bag reject", () => s(T.PlainDate.from({ year: 2026, month: 2, day: 31 }, { overflow: "reject" })));
  one("date new", () => s(new T.PlainDate(2024, 2, 29)));
  one("date new bad", () => s(new T.PlainDate(2023, 2, 29)));
  one("date fields", () => {
    const d = T.PlainDate.from("2026-03-15");
    return [d.year, d.month, d.monthCode, d.day, d.dayOfWeek, d.dayOfYear, d.weekOfYear, d.yearOfWeek, d.daysInMonth, d.daysInYear, d.inLeapYear, d.calendarId].join(" ");
  });
  one("date add month end", () => s(T.PlainDate.from("2026-01-31").add({ months: 1 })));
  one("date add reject", () => s(T.PlainDate.from("2026-01-31").add({ months: 1 }, { overflow: "reject" })));
  one("date subtract", () => s(T.PlainDate.from("2026-03-01").subtract({ days: 1 })));
  one("date add duration string", () => s(T.PlainDate.from("2026-03-15").add("P1Y2M3W4D")));
  one("date until", () => s(T.PlainDate.from("2026-01-01").until("2026-12-25")));
  one("date until months", () => s(T.PlainDate.from("2026-01-01").until("2026-12-25", { largestUnit: "months" })));
  one("date since years", () => s(T.PlainDate.from("2026-03-15").since("1990-04-12", { largestUnit: "years" })));
  one("date since rounded", () => s(T.PlainDate.from("2026-03-15").since("1990-04-12", { largestUnit: "years", smallestUnit: "months", roundingMode: "halfExpand" })));
  one("date with", () => s(T.PlainDate.from("2026-03-15").with({ day: 1 })));
  one("date with monthCode", () => s(T.PlainDate.from("2026-03-15").with({ monthCode: "M12" })));
  one("date compare", () => [T.PlainDate.compare("2026-03-15", "2026-03-16"), T.PlainDate.compare("2026-03-15", "2026-03-15")].join(" "));
  one("date equals", () => T.PlainDate.from("2026-03-15").equals("2026-03-15"));
  one("date sort", () => ["2026-03-15", "2025-12-31", "2026-01-01"].map((x) => T.PlainDate.from(x)).sort(T.PlainDate.compare).map(s).join(" "));
  one("date toPlainDateTime", () => s(T.PlainDate.from("2026-03-15").toPlainDateTime("13:45")));
  one("date toZonedDateTime", () => s(T.PlainDate.from("2026-03-15").toZonedDateTime("America/New_York")));
  one("date toZonedDateTime time", () => s(T.PlainDate.from("2026-03-15").toZonedDateTime({ timeZone: "Asia/Tokyo", plainTime: "09:30" })));
  one("date toPlainYearMonth", () => s(T.PlainDate.from("2026-03-15").toPlainYearMonth()));
  one("date toPlainMonthDay", () => s(T.PlainDate.from("2026-03-15").toPlainMonthDay()));
  one("date toString calendar always", () => T.PlainDate.from("2026-03-15").toString({ calendarName: "always" }));
  one("date bad string", () => s(T.PlainDate.from("2026-13-01")));
  one("date valueOf", () => T.PlainDate.from("2026-03-15") < T.PlainDate.from("2026-03-16"));
  one("date JSON", () => JSON.stringify({ d: T.PlainDate.from("2026-03-15") }));
  one("date toStringTag", () => Object.prototype.toString.call(T.PlainDate.from("2026-03-15")));
  one("date calendar hebrew", () => {
    const d = T.PlainDate.from("2026-03-15").withCalendar("hebrew");
    return [d.year, d.monthCode, d.day, d.monthsInYear, s(d)].join(" ");
  });
  one("date calendar japanese era", () => {
    const d = T.PlainDate.from({ year: 2026, month: 3, day: 15, calendar: "japanese" });
    return [d.era, d.eraYear].join(" ");
  });

  // PlainTime.
  one("time from", () => s(T.PlainTime.from("13:45:30.123456789")));
  one("time new", () => s(new T.PlainTime(9, 5)));
  one("time fields", () => {
    const t = T.PlainTime.from("13:45:30.123456789");
    return [t.hour, t.minute, t.second, t.millisecond, t.microsecond, t.nanosecond].join(" ");
  });
  one("time add wraps", () => s(T.PlainTime.from("23:30").add({ hours: 1 })));
  one("time until", () => s(T.PlainTime.from("09:00").until("17:30")));
  one("time round", () => s(T.PlainTime.from("13:45:30").round("hour")));
  one("time round increment", () => s(T.PlainTime.from("13:52").round({ smallestUnit: "minute", roundingIncrement: 15 })));
  one("time toString minute", () => T.PlainTime.from("13:45:30.5").toString({ smallestUnit: "minute" }));
  one("time toString digits", () => T.PlainTime.from("13:45:30.5").toString({ fractionalSecondDigits: 3 }));
  one("time with", () => s(T.PlainTime.from("13:45").with({ minute: 0 })));
  one("time compare", () => T.PlainTime.compare("09:00", "08:59"));
  one("time bad", () => s(new T.PlainTime(25)));

  // PlainDateTime.
  one("datetime from", () => s(T.PlainDateTime.from("2026-03-15T13:45:30")));
  one("datetime new", () => s(new T.PlainDateTime(2026, 3, 15, 13, 45)));
  one("datetime add", () => s(T.PlainDateTime.from("2026-03-15T23:00").add({ hours: 2 })));
  one("datetime until", () => s(T.PlainDateTime.from("2026-03-15T08:00").until("2026-03-17T10:30")));
  one("datetime until hours", () => s(T.PlainDateTime.from("2026-03-15T08:00").until("2026-03-17T10:30", { largestUnit: "hours" })));
  one("datetime round day", () => s(T.PlainDateTime.from("2026-03-15T13:00").round("day")));
  one("datetime with", () => s(T.PlainDateTime.from("2026-03-15T13:45").with({ month: 12, hour: 0 })));
  one("datetime withPlainTime", () => s(T.PlainDateTime.from("2026-03-15T13:45").withPlainTime("06:00")));
  one("datetime toZoned DST gap", () => s(T.PlainDateTime.from("2026-03-08T02:30").toZonedDateTime("America/New_York")));
  one("datetime toZoned DST gap earlier", () => s(T.PlainDateTime.from("2026-03-08T02:30").toZonedDateTime("America/New_York", { disambiguation: "earlier" })));
  one("datetime toZoned DST gap reject", () => s(T.PlainDateTime.from("2026-03-08T02:30").toZonedDateTime("America/New_York", { disambiguation: "reject" })));
  one("datetime toZoned DST overlap later", () => s(T.PlainDateTime.from("2026-11-01T01:30").toZonedDateTime("America/New_York", { disambiguation: "later" })));
  one("datetime toString", () => T.PlainDateTime.from("2026-03-15T13:45:30.1").toString({ smallestUnit: "second" }));
  one("datetime compare", () => T.PlainDateTime.compare("2026-03-15T13:45", "2026-03-15"));

  // ZonedDateTime.
  one("zoned from", () => s(T.ZonedDateTime.from("2026-03-15T13:45[Europe/Berlin]")));
  one("zoned fields", () => {
    const z = T.ZonedDateTime.from("2026-07-01T12:00[America/Los_Angeles]");
    return [z.timeZoneId, z.offset, z.offsetNanoseconds, z.epochMilliseconds, z.hour, z.hoursInDay].join(" ");
  });
  one("zoned epochNanoseconds", () => T.ZonedDateTime.from("2026-07-01T12:00Z[UTC]").epochNanoseconds);
  one("zoned new", () => s(new T.ZonedDateTime(1773582300000000000n, "Asia/Kolkata")));
  one("zoned from bag", () => s(T.ZonedDateTime.from({ year: 2026, month: 3, day: 15, hour: 9, timeZone: "Australia/Sydney" })));
  one("zoned offset mismatch", () => s(T.ZonedDateTime.from("2026-07-01T12:00+01:00[Europe/Paris]")));
  one("zoned offset prefer", () => s(T.ZonedDateTime.from("2026-07-01T12:00+01:00[Europe/Paris]", { offset: "prefer" })));
  one("zoned add across DST", () => s(T.ZonedDateTime.from("2026-03-07T12:00[America/New_York]").add({ days: 1 })));
  one("zoned add 24h across DST", () => s(T.ZonedDateTime.from("2026-03-07T12:00[America/New_York]").add({ hours: 24 })));
  one("zoned hoursInDay DST", () => T.ZonedDateTime.from("2026-03-08T12:00[America/New_York]").hoursInDay);
  one("zoned until", () => s(T.ZonedDateTime.from("2026-03-07T12:00[America/New_York]").until("2026-03-09T12:00[America/New_York]", { largestUnit: "hours" })));
  one("zoned since days", () => s(T.ZonedDateTime.from("2026-03-09T12:00[America/New_York]").since("2026-03-07T12:00[America/New_York]", { largestUnit: "days" })));
  one("zoned round", () => s(T.ZonedDateTime.from("2026-03-15T13:45:30[Europe/London]").round("hour")));
  one("zoned withTimeZone", () => s(T.ZonedDateTime.from("2026-03-15T13:45[Europe/London]").withTimeZone("Asia/Tokyo")));
  one("zoned withPlainTime", () => s(T.ZonedDateTime.from("2026-03-15T13:45[Europe/London]").withPlainTime("08:00")));
  one("zoned with", () => s(T.ZonedDateTime.from("2026-03-15T13:45[Europe/London]").with({ day: 1 })));
  one("zoned startOfDay", () => s(T.ZonedDateTime.from("2026-03-15T13:45[Asia/Kathmandu]").startOfDay()));
  one("zoned next transition", () => s(T.ZonedDateTime.from("2026-01-01T00:00[Europe/Berlin]").getTimeZoneTransition("next")));
  one("zoned previous transition", () => s(T.ZonedDateTime.from("2026-06-01T00:00[America/Chicago]").getTimeZoneTransition({ direction: "previous" })));
  one("zoned no transition", () => String(T.ZonedDateTime.from("2026-06-01T00:00[UTC]").getTimeZoneTransition("next")));
  one("zoned toInstant", () => s(T.ZonedDateTime.from("2026-03-15T13:45[Asia/Kolkata]").toInstant()));
  one("zoned toPlainDate", () => s(T.ZonedDateTime.from("2026-03-15T23:45[Asia/Kolkata]").toPlainDate()));
  one("zoned toString no zone", () => T.ZonedDateTime.from("2026-03-15T13:45[Asia/Kolkata]").toString({ timeZoneName: "never" }));
  one("zoned toString no offset", () => T.ZonedDateTime.from("2026-03-15T13:45[Asia/Kolkata]").toString({ offset: "never" }));
  one("zoned compare", () => T.ZonedDateTime.compare("2026-03-15T13:45[Asia/Kolkata]", "2026-03-15T09:15+01:00[Europe/Paris]"));
  one("zoned equals other zone", () => T.ZonedDateTime.from("2026-03-15T13:45[Asia/Kolkata]").equals("2026-03-15T09:15+01:00[Europe/Paris]"));
  one("zoned bad zone", () => s(T.ZonedDateTime.from("2026-03-15T13:45[Mars/Olympus]")));
  one("zoned offset zone", () => s(T.ZonedDateTime.from("2026-03-15T13:45+05:30[+05:30]")));
  one("zoned 1900 LMT", () => s(T.ZonedDateTime.from("1880-01-01T12:00[Europe/Amsterdam]")));

  // Instant.
  one("instant from", () => s(T.Instant.from("2026-03-15T13:45:30.5+01:00")));
  one("instant ms", () => s(T.Instant.fromEpochMilliseconds(1773582300000)));
  one("instant ns", () => s(T.Instant.fromEpochNanoseconds(1773582300123456789n)));
  one("instant fields", () => {
    const i = T.Instant.from("2026-03-15T12:00Z");
    return `${i.epochMilliseconds} ${i.epochNanoseconds}`;
  });
  one("instant add", () => s(T.Instant.from("2026-03-15T12:00Z").add({ hours: 36 })));
  one("instant add days", () => s(T.Instant.from("2026-03-15T12:00Z").add({ days: 1 })));
  one("instant until", () => s(T.Instant.from("2026-03-15T12:00Z").until("2026-03-16T13:30:15Z")));
  one("instant until largest", () => s(T.Instant.from("2026-03-15T12:00Z").until("2026-03-16T13:30:15Z", { largestUnit: "hours", smallestUnit: "minutes" })));
  one("instant round", () => s(T.Instant.from("2026-03-15T12:34:56.789Z").round({ smallestUnit: "second", roundingMode: "floor" })));
  one("instant toString zone", () => T.Instant.from("2026-03-15T12:00Z").toString({ timeZone: "Asia/Tokyo" }));
  one("instant toZoned", () => s(T.Instant.from("2026-03-15T12:00Z").toZonedDateTimeISO("America/Sao_Paulo")));
  one("instant compare", () => T.Instant.compare("2026-03-15T12:00Z", "2026-03-15T13:00+02:00"));
  one("instant no zone", () => s(T.Instant.from("2026-03-15T12:00")));

  // Duration.
  one("duration from", () => s(T.Duration.from("P1Y2M3DT4H5M6.789S")));
  one("duration from bag", () => s(T.Duration.from({ hours: 90, minutes: 30 })));
  one("duration new", () => s(new T.Duration(0, 0, 0, 1, 2)));
  one("duration fields", () => {
    const d = T.Duration.from("-PT1H30M");
    return [d.hours, d.minutes, d.sign, d.blank].join(" ");
  });
  one("duration negated abs", () => [s(T.Duration.from("PT1H").negated()), s(T.Duration.from("-PT1H").abs())].join(" "));
  one("duration add", () => s(T.Duration.from("PT1H").add({ minutes: 90 })));
  one("duration add calendar", () => s(T.Duration.from("P1M").add({ days: 1 })));
  one("duration with", () => s(T.Duration.from("PT1H30M").with({ minutes: 0 })));
  one("duration round balance", () => s(T.Duration.from({ minutes: 150 }).round({ largestUnit: "hours" })));
  one("duration round relative", () => s(T.Duration.from({ days: 45 }).round({ largestUnit: "months", relativeTo: "2026-01-01" })));
  one("duration round relative zoned", () => s(T.Duration.from({ hours: 48 }).round({ largestUnit: "days", relativeTo: "2026-03-07T12:00[America/New_York]" })));
  one("duration round no relative", () => s(T.Duration.from({ days: 45 }).round({ largestUnit: "months" })));
  one("duration total", () => T.Duration.from("PT1H30M").total("minutes"));
  one("duration total relative", () => T.Duration.from("P1M").total({ unit: "days", relativeTo: "2026-02-01" }));
  one("duration compare", () => T.Duration.compare("PT90M", "PT1H30M"));
  one("duration compare relative", () => T.Duration.compare("P1M", "P30D", { relativeTo: "2026-02-01" }));
  one("duration toString digits", () => T.Duration.from("PT1.5S").toString({ fractionalSecondDigits: 3 }));
  one("duration mixed signs", () => s(T.Duration.from({ hours: 1, minutes: -1 })));
  one("duration zero", () => s(new T.Duration()));

  // PlainYearMonth and PlainMonthDay.
  one("yearmonth from", () => s(T.PlainYearMonth.from("2026-03")));
  one("yearmonth fields", () => {
    const ym = T.PlainYearMonth.from("2024-02");
    return [ym.year, ym.month, ym.monthCode, ym.daysInMonth, ym.inLeapYear].join(" ");
  });
  one("yearmonth add", () => s(T.PlainYearMonth.from("2026-11").add({ months: 3 })));
  one("yearmonth until", () => s(T.PlainYearMonth.from("2026-03").until("2028-01")));
  one("yearmonth toPlainDate", () => s(T.PlainYearMonth.from("2026-03").toPlainDate({ day: 15 })));
  one("yearmonth compare", () => T.PlainYearMonth.compare("2026-03", "2026-02"));
  one("monthday from", () => s(T.PlainMonthDay.from("--04-12")));
  one("monthday from bag", () => s(T.PlainMonthDay.from({ month: 2, day: 29 })));
  one("monthday fields", () => {
    const md = T.PlainMonthDay.from("--02-29");
    return [md.monthCode, md.day].join(" ");
  });
  one("monthday toPlainDate leap", () => s(T.PlainMonthDay.from("--02-29").toPlainDate({ year: 2027 })));
  one("monthday equals", () => T.PlainMonthDay.from("--04-12").equals({ monthCode: "M04", day: 12 }));

  // Errors and types.
  one("not new", () => T.PlainDate(2026, 1, 1));
  one("bad option", () => s(T.PlainDate.from("2026-01-31").add({ months: 1 }, { overflow: "sometimes" })));
  one("bad unit", () => s(T.PlainTime.from("12:00").round("fortnight")));
  one("bad type", () => s(T.PlainDate.from(42)));
  one("empty bag", () => s(T.Duration.from({})));
  one("with calendar", () => s(T.PlainDate.from("2026-03-15").with({ calendar: "hebrew" })));

  // toLocaleString, through Intl (fixed locale; zones given).
  one("locale date", () => T.PlainDate.from("2026-03-15").toLocaleString("en-US"));
  one("locale date de long", () => T.PlainDate.from("2026-03-15").toLocaleString("de-DE", { dateStyle: "long" }));
  one("locale time", () => T.PlainTime.from("13:45:30").toLocaleString("en-GB"));
  one("locale zoned", () => T.ZonedDateTime.from("2026-03-15T13:45[Asia/Tokyo]").toLocaleString("en-US", { hour: "numeric", minute: "2-digit" }));
  one("locale yearmonth", () => T.PlainYearMonth.from("2026-03").toLocaleString("en-US", { year: "numeric", month: "long" }));
  // What the Calendar app formats with (#639).
  one("locale date weekday", () => T.PlainDate.from("2026-11-30").toLocaleString("en-US", { weekday: "short" }));
  one("locale date short", () => T.PlainDate.from("2026-12-06").toLocaleString("en-US", { day: "numeric", month: "short", year: "numeric" }));
  one("locale time hour", () => new T.PlainTime(9).toLocaleString("en-GB", { hour: "numeric" }));
  one("zoned toString rfc", () => T.PlainDate.from("2026-07-01").toZonedDateTime({ timeZone: "America/Los_Angeles", plainTime: { hour: 9, minute: 30 } }).toString({ smallestUnit: "second", timeZoneName: "never" }));
  one("zoned toPlainTime minute", () => T.ZonedDateTime.from("2026-03-15T13:45:30[Asia/Kolkata]").toPlainTime().toString({ smallestUnit: "minute" }));
  one("date toZoned UTC ms", () => T.PlainDate.from("2026-12-24").toZonedDateTime("UTC").epochMilliseconds);
  return out;
}
