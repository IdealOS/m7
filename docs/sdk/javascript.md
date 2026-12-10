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
- From app-host: `console`, `setTimeout`, `setInterval`, `clearTimeout`,
  `clearInterval`, `queueMicrotask`.

## Not there

| missing | instead |
| --- | --- |
| `Intl` (`NumberFormat`, `DateTimeFormat`, `Collator`, `PluralRules`, `Segmenter`...) | format by hand for now; the SDK's `byteText` and `progressText` cover sizes and counts, and `MONTH_NAMES` and the date helpers cover calendar dates |
| `Temporal` | `Date`, and the SDK's calendar-date helpers (`parseIsoDate`, `formatIsoDate`, `daysInMonth`...) |
| `fetch`, `XMLHttpRequest`, `WebSocket` | a system service (`weather`, `feed`), or a `web` page; see [permissions.md](permissions.md#services) |
| `TextEncoder`, `TextDecoder` | none yet |
| `URL`, `URLSearchParams` | none yet |
| `structuredClone` | `JSON.parse(JSON.stringify(x))` for plain data |
| `crypto.randomUUID`, `crypto.getRandomValues` | document ids come from the database (`db.put`); `Math.random` for anything else that isn't secret |
| `localStorage`, `IndexedDB` | the database, and `stored` for settings ([data.md](data.md)) |
| the DOM, `document`, `window`, `requestAnimationFrame` | widgets ([ui.md](ui.md)); `transition` for animation |

## Watch out: the locale methods ignore the locale

`toLocaleString`, `toLocaleDateString` and `localeCompare` exist but act as if
every locale were plain English with no grouping: `(1234567.5).toLocaleString("de-DE")`
is `"1234567.5"`, and `"é".localeCompare("f")` is `1` because it compares code
points. Sort names with your own key (lower-cased, accents stripped with
`normalize("NFD").replace(/\p{M}/gu, "")`), and group digits by hand.

## Watch out: TypeScript thinks they're there

The SDK's TypeScript settings use the standard ES2023 library, which declares
`Intl` (and `toLocaleString` with locales), so code that uses them passes
`idealos check` and then throws `Intl is not defined` when the app runs. Until
the SDK's type definitions match the runtime, check this page before reaching
for a library object you know from the browser.

`Intl`, `Temporal` and the small web basics are planned for app-host itself, so
every app gets one shared copy that follows the system's language and time
zone settings, rather than each app bundling its own.
