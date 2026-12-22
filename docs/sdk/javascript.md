# JavaScript in IdealOS

Apps run in [QuickJS](https://bellard.org/quickjs/), not in a browser or Node.
The language is all there (ES2023 and some of ES2024), but many of the
standard library objects people expect from browsers are not. This page lists
what an app can rely on today.

## There

- The language: classes, modules, `async`/`await`, top-level `await`,
  generators, destructuring, `?.`, `??`, `BigInt`, `Proxy`, `WeakRef`.
- The built-in objects: `Array` (with `findLast`, `toSorted` and friends),
  `Object.groupBy`, `Map`, `Set`, `Promise`, `JSON`, `Math`, `RegExp` (with
  `\p{L}` property escapes), typed arrays, `ArrayBuffer`.
- `Date`, in the device's time zone.
- `String.prototype.normalize`.
- `Intl`, from app-host on [ICU4X](https://github.com/unicode-org/icu4x):
  `DateTimeFormat`, `NumberFormat`, `PluralRules`, `Collator`,
  `RelativeTimeFormat` and `ListFormat`, with `format`, `formatToParts`,
  `resolvedOptions`, `compare` and `select`, plus `Intl.getCanonicalLocales`.
  `toLocaleString`, `toLocaleDateString`, `toLocaleTimeString` and
  `localeCompare` go through it. The default locale is the process's `LANG`
  (the Settings language, for apps started after it was chosen; `en-US`
  without one) and the default time zone is the system's (the Settings time
  zone, likewise); any IANA zone
  works as `timeZone`, from data built into app-host. It's built the first
  time an app touches it, so an app that never does pays nothing. See below for
  what it doesn't do yet. The SDK's date helpers wrap it with the formatters
  kept: `whenText(ms, now)` ("9:05" today, "28 Nov" this year, "4 Mar 2025"),
  `dayText`, `timeText`, `dateTimeText`, `relativeDayText` ("Today",
  "Tomorrow"), `relativeDay` (the same inside a sentence, "today"), `daysFrom`
  (whole days between two times, by the calendar), `agoText` ("5 minutes ago"),
  and `dateFormat(locale, options)` for anything else. For numbers there are
  `numberText` ("2,000"), `countText(n, "email", "emails")` ("1 email",
  "2,000 emails") and `byteText` ("1.2 MB").
- `Temporal`, from app-host on [temporal_rs](https://github.com/boa-dev/temporal)
  (the engine Boa uses): `Temporal.Now`, `PlainDate`, `PlainTime`,
  `PlainDateTime`, `ZonedDateTime`, `Instant`, `Duration`, `PlainYearMonth`
  and `PlainMonthDay`, with `from`, `compare`, `equals`, `with`, `add`,
  `subtract`, `until`, `since`, `round`, `total`, `toString` and
  `toLocaleString` (through `Intl`), and the non-ISO calendars `Intl` knows
  (`hebrew`, `japanese`, `islamic-civil`...). Time zones come from the same
  built-in tz data as `Intl`, never the device's zoneinfo, and
  `Temporal.Now.timeZoneId()` is the same default zone `Intl` uses. Like
  `Intl`, it's built the first time an app touches it. TypeScript 5.9 doesn't
  declare it yet, so the SDK does, in `sdk/src/temporal.d.ts`, for what apps use
  so far; the SDK's date helpers reference it, so an app that imports them has
  the types. Add to it as you need more.
- From app-host: `console`, `setTimeout`, `setInterval`, `clearTimeout`,
  `clearInterval`, `queueMicrotask`.

## Not there

| missing | instead |
| --- | --- |
| `Intl.Segmenter`, `DisplayNames`, `DurationFormat`, `Locale`; `NumberFormat`'s `unit` style and `compact`/`scientific` notation; `formatRange` | the SDK's `byteText` (sizes, through `NumberFormat`, with options for powers of 1024 and decimals) and `progressText` cover sizes and counts; format the rest by hand |
| `Intl.DurationFormat`, so `Duration.prototype.toLocaleString` | it gives the ISO string (`PT1H30M`); format durations by hand |
| `fetch`, `XMLHttpRequest`, `WebSocket` | a system service (`weather`, `feed`), or a `web` page; see [permissions.md](permissions.md#services) |
| `TextEncoder`, `TextDecoder` | none yet |
| `URL`, `URLSearchParams` | none yet |
| `structuredClone` | `JSON.parse(JSON.stringify(x))` for plain data |
| `crypto.randomUUID`, `crypto.getRandomValues` | document ids come from the database (`db.put`); `Math.random` for anything else that isn't secret |
| `localStorage`, `IndexedDB` | the database, and `stored` for settings ([data.md](data.md)) |
| the DOM, `document`, `window`, `requestAnimationFrame` | widgets ([ui.md](ui.md)); `transition` for animation |

## Watch out: where `Intl` differs from a browser's

- Numeric dates may be zero-padded where a browser's aren't: `de-DE` gives
  `15.03.2026` for `{year, month, day: "numeric"}` (Chrome: `15.3.2026`). ICU4X
  picks the locale's pattern for a set of fields rather than following
  `"numeric"` and `"2-digit"` field by field.
- English times put a narrow no-break space (U+202F) before AM/PM, as CLDR
  says; Chrome and Node patch it back to a plain space. Don't compare formatted
  strings with literals that have a plain space.
- `weekday: "narrow"` gives the short name ("Mon", not "M"). For a letter, take
  the short name's first.
- `dateStyle` and `timeStyle` share one length (the date's wins).
- `Date`'s own methods (`getHours`...) use the C library's time zone data (the
  device's zoneinfo); `Intl` and `toLocale*String` use app-host's built-in copy.
  They agree on current images, but on an image without zoneinfo `Date` would
  fall back to UTC while `Intl` stays right.

## Watch out: where `Temporal` differs from a browser's

- `PlainYearMonth` and `PlainMonthDay` in the ISO calendar format with
  `toLocaleString` in any locale; the spec (and Chrome) throw a `RangeError`
  unless the calendars match.
- `toLocaleString` takes `Intl.DateTimeFormat`'s options and has its quirks
  (above).
- There's no `Temporal.Calendar` or `Temporal.TimeZone` object (they left the
  proposal): calendars and zones are strings, as in current browsers.
- Values are kept as strings inside, so each method is one call into Rust and
  getters are free; don't expect `Temporal` objects to be cheaper than `Date`
  in a tight loop.

## Watch out: TypeScript thinks more is there

The SDK's TypeScript settings use the standard ES2023 library, which declares
all of `Intl`, so code that uses a missing piece
passes `idealos check` and then throws when the app runs. Until the SDK's type
definitions match the runtime, check this page before reaching for a library
object you know from the browser.

The small web basics are planned for app-host itself, like `Intl` and
`Temporal`, so every app gets one shared copy that follows the system's language
and time zone settings, rather than each app bundling its own.
