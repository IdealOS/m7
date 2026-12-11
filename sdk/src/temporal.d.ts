// Types for the parts of Temporal that apps use. app-host has Temporal (see
// docs/sdk/javascript.md), and so does Node 26, which runs the tests, but
// TypeScript 5.9 doesn't declare it yet. Files that use Temporal reference this
// one (`/// <reference path=".../sdk/src/temporal.d.ts" />`); date.ts does, so
// anything importing the SDK's date helpers has it. Add to it as apps need more.

declare namespace Temporal {
  type Overflow = { overflow?: "constrain" | "reject" };
  type DateUnit = "year" | "years" | "month" | "months" | "week" | "weeks" | "day" | "days";

  interface DateLike {
    year?: number;
    month?: number;
    monthCode?: string;
    day?: number;
  }

  interface DurationLike {
    years?: number;
    months?: number;
    weeks?: number;
    days?: number;
    hours?: number;
    minutes?: number;
    seconds?: number;
    milliseconds?: number;
  }

  class Duration {
    static from(d: Duration | DurationLike | string): Duration;
    readonly years: number;
    readonly months: number;
    readonly weeks: number;
    readonly days: number;
    readonly hours: number;
    readonly minutes: number;
    readonly seconds: number;
    readonly milliseconds: number;
    readonly sign: -1 | 0 | 1;
    total(unit: DateUnit | "hours" | "minutes" | "seconds" | { unit: string; relativeTo?: PlainDate | string }): number;
    toString(): string;
  }

  class PlainDate {
    constructor(year: number, month: number, day: number);
    static from(d: PlainDate | DateLike | string, options?: Overflow): PlainDate;
    static compare(a: PlainDate | string, b: PlainDate | string): -1 | 0 | 1;
    readonly year: number;
    readonly month: number;
    readonly monthCode: string;
    readonly day: number;
    /** 1 for Monday to 7 for Sunday. */
    readonly dayOfWeek: number;
    readonly daysInMonth: number;
    readonly inLeapYear: boolean;
    add(d: Duration | DurationLike | string, options?: Overflow): PlainDate;
    subtract(d: Duration | DurationLike | string, options?: Overflow): PlainDate;
    until(other: PlainDate | string, options?: { largestUnit?: DateUnit }): Duration;
    since(other: PlainDate | string, options?: { largestUnit?: DateUnit }): Duration;
    with(d: DateLike, options?: Overflow): PlainDate;
    equals(other: PlainDate | string): boolean;
    toPlainYearMonth(): PlainYearMonth;
    toPlainMonthDay(): PlainMonthDay;
    /** The day's start in `timeZone`, or `plainTime` (`"09:30"`) on it. */
    toZonedDateTime(timeZone: string | { timeZone: string; plainTime?: string }): ZonedDateTime;
    toString(): string;
    toLocaleString(locales?: string | string[], options?: Intl.DateTimeFormatOptions): string;
  }

  class PlainYearMonth {
    constructor(year: number, month: number);
    static from(d: PlainYearMonth | { year: number; month: number } | string, options?: Overflow): PlainYearMonth;
    readonly year: number;
    readonly month: number;
    readonly daysInMonth: number;
    readonly inLeapYear: boolean;
    add(d: Duration | DurationLike | string): PlainYearMonth;
    subtract(d: Duration | DurationLike | string): PlainYearMonth;
    toPlainDate(day: { day: number }): PlainDate;
    toString(): string;
  }

  class PlainMonthDay {
    constructor(month: number, day: number);
    static from(d: PlainMonthDay | { month?: number; monthCode?: string; day: number } | string, options?: Overflow): PlainMonthDay;
    readonly monthCode: string;
    readonly day: number;
    equals(other: PlainMonthDay | string): boolean;
    toPlainDate(year: { year: number }): PlainDate;
    toString(): string;
    toLocaleString(locales?: string | string[], options?: Intl.DateTimeFormatOptions): string;
  }

  class Instant {
    static fromEpochMilliseconds(ms: number): Instant;
    readonly epochMilliseconds: number;
    toZonedDateTimeISO(timeZone: string): ZonedDateTime;
    toString(): string;
  }

  class ZonedDateTime {
    readonly year: number;
    readonly month: number;
    readonly day: number;
    readonly hour: number;
    readonly minute: number;
    readonly second: number;
    readonly timeZoneId: string;
    /** The UTC offset there and then: `"-08:00"`. */
    readonly offset: string;
    readonly epochMilliseconds: number;
    toPlainDate(): PlainDate;
    toInstant(): Instant;
    toString(): string;
  }

  namespace Now {
    function instant(): Instant;
    function timeZoneId(): string;
    function plainDateISO(timeZone?: string): PlainDate;
  }
}
