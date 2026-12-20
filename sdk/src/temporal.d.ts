// Types for Temporal as app-host has it (crates/app-host/src/temporal, checked
// by crates/app-host/tests/temporal against V8's). Node 26, which runs the
// tests, has Temporal too, but TypeScript 5.9 doesn't declare it yet. Files
// that use Temporal reference this one
// (`/// <reference path=".../sdk/src/temporal.d.ts" />`); date.ts does, so
// anything importing the SDK's date helpers has it.
//
// Everything app-host implements is here. What it doesn't (Intl.DurationFormat
// behind Duration.toLocaleString, the calendar and time zone protocol objects
// of older drafts) isn't, so a type error means it won't run either.

declare namespace Temporal {
  type Overflow = "constrain" | "reject";
  type Disambiguation = "compatible" | "earlier" | "later" | "reject";
  type OffsetOption = "use" | "ignore" | "prefer" | "reject";
  type RoundingMode =
    | "ceil"
    | "floor"
    | "expand"
    | "trunc"
    | "halfCeil"
    | "halfFloor"
    | "halfExpand"
    | "halfTrunc"
    | "halfEven";
  type CalendarName = "auto" | "always" | "never" | "critical";

  type DateUnit = "year" | "years" | "month" | "months" | "week" | "weeks" | "day" | "days";
  type TimeUnit =
    | "hour"
    | "hours"
    | "minute"
    | "minutes"
    | "second"
    | "seconds"
    | "millisecond"
    | "milliseconds"
    | "microsecond"
    | "microseconds"
    | "nanosecond"
    | "nanoseconds";
  type Unit = DateUnit | TimeUnit;
  /** The units an exact time (an Instant) can be measured in. */
  type ExactUnit = TimeUnit;

  /** A calendar, by its id: `"iso8601"`, `"gregory"`, `"hebrew"`, `"japanese"`… */
  type CalendarLike = string | PlainDate | PlainDateTime | ZonedDateTime | PlainYearMonth | PlainMonthDay;
  /** A time zone, by its IANA id (`"America/Los_Angeles"`) or an offset (`"+05:30"`). */
  type TimeZoneLike = string | ZonedDateTime;

  interface AssignmentOptions {
    overflow?: Overflow;
  }
  interface ToZonedOptions {
    disambiguation?: Disambiguation;
  }
  interface ZonedFromOptions {
    overflow?: Overflow;
    disambiguation?: Disambiguation;
    offset?: OffsetOption;
  }

  interface DifferenceOptions<U extends string> {
    largestUnit?: U | "auto";
    smallestUnit?: U;
    roundingMode?: RoundingMode;
    roundingIncrement?: number;
  }
  interface RoundOptions<U extends string> {
    smallestUnit: U;
    roundingMode?: RoundingMode;
    roundingIncrement?: number;
  }
  interface DurationRoundOptions {
    largestUnit?: Unit | "auto";
    smallestUnit?: Unit;
    roundingMode?: RoundingMode;
    roundingIncrement?: number;
    /** Needed to balance into or out of years, months and weeks. */
    relativeTo?: PlainDate | PlainDateTime | ZonedDateTime | string;
  }
  interface DurationTotalOptions {
    unit: Unit;
    relativeTo?: PlainDate | PlainDateTime | ZonedDateTime | string;
  }

  interface ShowCalendarOption {
    calendarName?: CalendarName;
  }
  interface TimeToStringOptions {
    /** Digits after the seconds' point: 0 to 9, or "auto" (as many as needed). */
    fractionalSecondDigits?: "auto" | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9;
    /** Overrides fractionalSecondDigits: `"minute"` gives `"13:45"`. */
    smallestUnit?: "minute" | "second" | "millisecond" | "microsecond" | "nanosecond";
    roundingMode?: RoundingMode;
  }
  interface ZonedToStringOptions extends TimeToStringOptions, ShowCalendarOption {
    timeZoneName?: "auto" | "never" | "critical";
    offset?: "auto" | "never";
  }
  interface InstantToStringOptions extends TimeToStringOptions {
    /** Write it as the wall time and offset there, not in UTC. */
    timeZone?: TimeZoneLike;
  }

  // Property bags: what `from` and `with` take.
  interface DateLike {
    year?: number;
    month?: number;
    monthCode?: string;
    day?: number;
    era?: string;
    eraYear?: number;
    calendar?: CalendarLike;
  }
  interface TimeLike {
    hour?: number;
    minute?: number;
    second?: number;
    millisecond?: number;
    microsecond?: number;
    nanosecond?: number;
  }
  interface DateTimeLike extends DateLike, TimeLike {}
  interface ZonedDateTimeLike extends DateTimeLike {
    timeZone?: TimeZoneLike;
    offset?: string;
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
    microseconds?: number;
    nanoseconds?: number;
  }

  type DurationArg = Duration | DurationLike | string;

  /** Fields every date type has. */
  interface DateFields {
    readonly calendarId: string;
    readonly year: number;
    readonly month: number;
    readonly monthCode: string;
    readonly day: number;
    readonly era: string | undefined;
    readonly eraYear: number | undefined;
    /** 1 for Monday to 7 for Sunday. */
    readonly dayOfWeek: number;
    readonly dayOfYear: number;
    readonly weekOfYear: number | undefined;
    readonly yearOfWeek: number | undefined;
    readonly daysInWeek: number;
    readonly daysInMonth: number;
    readonly daysInYear: number;
    readonly monthsInYear: number;
    readonly inLeapYear: boolean;
  }
  interface TimeFields {
    readonly hour: number;
    readonly minute: number;
    readonly second: number;
    readonly millisecond: number;
    readonly microsecond: number;
    readonly nanosecond: number;
  }

  // Each class's value is printed by toString and by JSON.stringify, and
  // can't be compared with < or >: valueOf throws. Use compare() or equals().

  class Duration {
    constructor(
      years?: number,
      months?: number,
      weeks?: number,
      days?: number,
      hours?: number,
      minutes?: number,
      seconds?: number,
      milliseconds?: number,
      microseconds?: number,
      nanoseconds?: number,
    );
    static from(d: DurationArg): Duration;
    static compare(a: DurationArg, b: DurationArg, options?: { relativeTo?: PlainDate | PlainDateTime | ZonedDateTime | string }): -1 | 0 | 1;
    readonly years: number;
    readonly months: number;
    readonly weeks: number;
    readonly days: number;
    readonly hours: number;
    readonly minutes: number;
    readonly seconds: number;
    readonly milliseconds: number;
    readonly microseconds: number;
    readonly nanoseconds: number;
    readonly sign: -1 | 0 | 1;
    /** Whether every field is 0. */
    readonly blank: boolean;
    with(d: DurationLike): Duration;
    negated(): Duration;
    abs(): Duration;
    add(d: DurationArg): Duration;
    subtract(d: DurationArg): Duration;
    round(options: Unit | DurationRoundOptions): Duration;
    total(options: Unit | DurationTotalOptions): number;
    toString(options?: TimeToStringOptions): string;
    /** The ISO string: app-host has no Intl.DurationFormat yet. */
    toLocaleString(): string;
    toJSON(): string;
  }

  class PlainDate implements DateFields {
    constructor(year: number, month: number, day: number, calendar?: CalendarLike);
    static from(d: PlainDate | PlainDateTime | ZonedDateTime | DateLike | string, options?: AssignmentOptions): PlainDate;
    static compare(a: PlainDate | DateLike | string, b: PlainDate | DateLike | string): -1 | 0 | 1;
    readonly calendarId: string;
    readonly year: number;
    readonly month: number;
    readonly monthCode: string;
    readonly day: number;
    readonly era: string | undefined;
    readonly eraYear: number | undefined;
    /** 1 for Monday to 7 for Sunday. */
    readonly dayOfWeek: number;
    readonly dayOfYear: number;
    readonly weekOfYear: number | undefined;
    readonly yearOfWeek: number | undefined;
    readonly daysInWeek: number;
    readonly daysInMonth: number;
    readonly daysInYear: number;
    readonly monthsInYear: number;
    readonly inLeapYear: boolean;
    add(d: DurationArg, options?: AssignmentOptions): PlainDate;
    subtract(d: DurationArg, options?: AssignmentOptions): PlainDate;
    until(other: PlainDate | DateLike | string, options?: DifferenceOptions<DateUnit>): Duration;
    since(other: PlainDate | DateLike | string, options?: DifferenceOptions<DateUnit>): Duration;
    with(d: Omit<DateLike, "calendar">, options?: AssignmentOptions): PlainDate;
    withCalendar(calendar: CalendarLike): PlainDate;
    equals(other: PlainDate | DateLike | string): boolean;
    /** At `time` (`"13:45"`), or midnight. */
    toPlainDateTime(time?: PlainTime | TimeLike | string): PlainDateTime;
    /** The day's start in `timeZone`, or `plainTime` (`"09:30"`) on it. */
    toZonedDateTime(timeZone: string | { timeZone: TimeZoneLike; plainTime?: PlainTime | TimeLike | string }): ZonedDateTime;
    toPlainYearMonth(): PlainYearMonth;
    toPlainMonthDay(): PlainMonthDay;
    toString(options?: ShowCalendarOption): string;
    /** Formatted as the date it is, whatever the device's time zone. */
    toLocaleString(locales?: string | string[], options?: Intl.DateTimeFormatOptions): string;
    toJSON(): string;
  }

  class PlainTime implements TimeFields {
    constructor(hour?: number, minute?: number, second?: number, millisecond?: number, microsecond?: number, nanosecond?: number);
    static from(t: PlainTime | PlainDateTime | ZonedDateTime | TimeLike | string, options?: AssignmentOptions): PlainTime;
    static compare(a: PlainTime | TimeLike | string, b: PlainTime | TimeLike | string): -1 | 0 | 1;
    readonly hour: number;
    readonly minute: number;
    readonly second: number;
    readonly millisecond: number;
    readonly microsecond: number;
    readonly nanosecond: number;
    /** Wraps past midnight: 23:30 plus an hour is 00:30. */
    add(d: DurationArg): PlainTime;
    subtract(d: DurationArg): PlainTime;
    until(other: PlainTime | TimeLike | string, options?: DifferenceOptions<TimeUnit>): Duration;
    since(other: PlainTime | TimeLike | string, options?: DifferenceOptions<TimeUnit>): Duration;
    with(t: TimeLike, options?: AssignmentOptions): PlainTime;
    round(options: TimeUnit | RoundOptions<TimeUnit>): PlainTime;
    equals(other: PlainTime | TimeLike | string): boolean;
    toString(options?: TimeToStringOptions): string;
    toLocaleString(locales?: string | string[], options?: Intl.DateTimeFormatOptions): string;
    toJSON(): string;
  }

  class PlainDateTime implements DateFields, TimeFields {
    constructor(
      year: number,
      month: number,
      day: number,
      hour?: number,
      minute?: number,
      second?: number,
      millisecond?: number,
      microsecond?: number,
      nanosecond?: number,
      calendar?: CalendarLike,
    );
    static from(d: PlainDateTime | PlainDate | ZonedDateTime | DateTimeLike | string, options?: AssignmentOptions): PlainDateTime;
    static compare(a: PlainDateTime | DateTimeLike | string, b: PlainDateTime | DateTimeLike | string): -1 | 0 | 1;
    readonly calendarId: string;
    readonly year: number;
    readonly month: number;
    readonly monthCode: string;
    readonly day: number;
    readonly era: string | undefined;
    readonly eraYear: number | undefined;
    readonly dayOfWeek: number;
    readonly dayOfYear: number;
    readonly weekOfYear: number | undefined;
    readonly yearOfWeek: number | undefined;
    readonly daysInWeek: number;
    readonly daysInMonth: number;
    readonly daysInYear: number;
    readonly monthsInYear: number;
    readonly inLeapYear: boolean;
    readonly hour: number;
    readonly minute: number;
    readonly second: number;
    readonly millisecond: number;
    readonly microsecond: number;
    readonly nanosecond: number;
    add(d: DurationArg, options?: AssignmentOptions): PlainDateTime;
    subtract(d: DurationArg, options?: AssignmentOptions): PlainDateTime;
    until(other: PlainDateTime | DateTimeLike | string, options?: DifferenceOptions<Unit>): Duration;
    since(other: PlainDateTime | DateTimeLike | string, options?: DifferenceOptions<Unit>): Duration;
    with(d: Omit<DateTimeLike, "calendar">, options?: AssignmentOptions): PlainDateTime;
    withPlainTime(time?: PlainTime | TimeLike | string): PlainDateTime;
    withCalendar(calendar: CalendarLike): PlainDateTime;
    round(options: "day" | "days" | TimeUnit | RoundOptions<"day" | "days" | TimeUnit>): PlainDateTime;
    equals(other: PlainDateTime | DateTimeLike | string): boolean;
    /** The moment it is in `timeZone`; a wall time a clock change skips or repeats per `disambiguation`. */
    toZonedDateTime(timeZone: TimeZoneLike, options?: ToZonedOptions): ZonedDateTime;
    toPlainDate(): PlainDate;
    toPlainTime(): PlainTime;
    toString(options?: TimeToStringOptions & ShowCalendarOption): string;
    toLocaleString(locales?: string | string[], options?: Intl.DateTimeFormatOptions): string;
    toJSON(): string;
  }

  class ZonedDateTime implements DateFields, TimeFields {
    constructor(epochNanoseconds: bigint, timeZone: TimeZoneLike, calendar?: CalendarLike);
    static from(z: ZonedDateTime | ZonedDateTimeLike | string, options?: ZonedFromOptions): ZonedDateTime;
    static compare(a: ZonedDateTime | ZonedDateTimeLike | string, b: ZonedDateTime | ZonedDateTimeLike | string): -1 | 0 | 1;
    readonly calendarId: string;
    readonly year: number;
    readonly month: number;
    readonly monthCode: string;
    readonly day: number;
    readonly era: string | undefined;
    readonly eraYear: number | undefined;
    readonly dayOfWeek: number;
    readonly dayOfYear: number;
    readonly weekOfYear: number | undefined;
    readonly yearOfWeek: number | undefined;
    readonly daysInWeek: number;
    readonly daysInMonth: number;
    readonly daysInYear: number;
    readonly monthsInYear: number;
    readonly inLeapYear: boolean;
    readonly hour: number;
    readonly minute: number;
    readonly second: number;
    readonly millisecond: number;
    readonly microsecond: number;
    readonly nanosecond: number;
    readonly timeZoneId: string;
    /** The UTC offset there and then: `"-08:00"`. */
    readonly offset: string;
    readonly offsetNanoseconds: number;
    readonly epochMilliseconds: number;
    readonly epochNanoseconds: bigint;
    /** 23 or 25 on a day the clocks change, else 24. */
    readonly hoursInDay: number;
    /** Days add by the calendar (the same wall time), hours by the clock. */
    add(d: DurationArg, options?: AssignmentOptions): ZonedDateTime;
    subtract(d: DurationArg, options?: AssignmentOptions): ZonedDateTime;
    until(other: ZonedDateTime | ZonedDateTimeLike | string, options?: DifferenceOptions<Unit>): Duration;
    since(other: ZonedDateTime | ZonedDateTimeLike | string, options?: DifferenceOptions<Unit>): Duration;
    with(d: Omit<ZonedDateTimeLike, "calendar" | "timeZone">, options?: ZonedFromOptions): ZonedDateTime;
    /** The same day at `time`, or its start. */
    withPlainTime(time?: PlainTime | TimeLike | string): ZonedDateTime;
    /** The same moment in another time zone. */
    withTimeZone(timeZone: TimeZoneLike): ZonedDateTime;
    withCalendar(calendar: CalendarLike): ZonedDateTime;
    round(options: "day" | "days" | TimeUnit | RoundOptions<"day" | "days" | TimeUnit>): ZonedDateTime;
    equals(other: ZonedDateTime | ZonedDateTimeLike | string): boolean;
    startOfDay(): ZonedDateTime;
    /** The next or previous time the zone's offset changes, or null. */
    getTimeZoneTransition(direction: "next" | "previous" | { direction: "next" | "previous" }): ZonedDateTime | null;
    toInstant(): Instant;
    toPlainDate(): PlainDate;
    toPlainTime(): PlainTime;
    toPlainDateTime(): PlainDateTime;
    /** `"2026-03-15T13:45:00+05:30[Asia/Kolkata]"`; `{ timeZoneName: "never" }` leaves off the zone. */
    toString(options?: ZonedToStringOptions): string;
    /** Formatted in its own time zone. */
    toLocaleString(locales?: string | string[], options?: Intl.DateTimeFormatOptions): string;
    toJSON(): string;
  }

  class Instant {
    constructor(epochNanoseconds: bigint);
    static from(i: Instant | ZonedDateTime | string): Instant;
    static fromEpochMilliseconds(ms: number): Instant;
    static fromEpochNanoseconds(ns: bigint): Instant;
    static compare(a: Instant | ZonedDateTime | string, b: Instant | ZonedDateTime | string): -1 | 0 | 1;
    readonly epochMilliseconds: number;
    readonly epochNanoseconds: bigint;
    /** Hours and smaller only: a day isn't a fixed length without a time zone. */
    add(d: DurationArg): Instant;
    subtract(d: DurationArg): Instant;
    until(other: Instant | ZonedDateTime | string, options?: DifferenceOptions<ExactUnit>): Duration;
    since(other: Instant | ZonedDateTime | string, options?: DifferenceOptions<ExactUnit>): Duration;
    round(options: ExactUnit | RoundOptions<ExactUnit>): Instant;
    equals(other: Instant | ZonedDateTime | string): boolean;
    toZonedDateTimeISO(timeZone: TimeZoneLike): ZonedDateTime;
    toString(options?: InstantToStringOptions): string;
    toLocaleString(locales?: string | string[], options?: Intl.DateTimeFormatOptions): string;
    toJSON(): string;
  }

  class PlainYearMonth {
    constructor(year: number, month: number, calendar?: CalendarLike, referenceDay?: number);
    static from(d: PlainYearMonth | { year?: number; month?: number; monthCode?: string; calendar?: CalendarLike } | string, options?: AssignmentOptions): PlainYearMonth;
    static compare(a: PlainYearMonth | string, b: PlainYearMonth | string): -1 | 0 | 1;
    readonly calendarId: string;
    readonly year: number;
    readonly month: number;
    readonly monthCode: string;
    readonly era: string | undefined;
    readonly eraYear: number | undefined;
    readonly daysInMonth: number;
    readonly daysInYear: number;
    readonly monthsInYear: number;
    readonly inLeapYear: boolean;
    add(d: DurationArg, options?: AssignmentOptions): PlainYearMonth;
    subtract(d: DurationArg, options?: AssignmentOptions): PlainYearMonth;
    until(other: PlainYearMonth | string, options?: DifferenceOptions<"year" | "years" | "month" | "months">): Duration;
    since(other: PlainYearMonth | string, options?: DifferenceOptions<"year" | "years" | "month" | "months">): Duration;
    with(d: { year?: number; month?: number; monthCode?: string }, options?: AssignmentOptions): PlainYearMonth;
    equals(other: PlainYearMonth | string): boolean;
    toPlainDate(day: { day: number }): PlainDate;
    toString(options?: ShowCalendarOption): string;
    toLocaleString(locales?: string | string[], options?: Intl.DateTimeFormatOptions): string;
    toJSON(): string;
  }

  class PlainMonthDay {
    constructor(month: number, day: number, calendar?: CalendarLike, referenceYear?: number);
    static from(d: PlainMonthDay | { month?: number; monthCode?: string; day: number; year?: number; calendar?: CalendarLike } | string, options?: AssignmentOptions): PlainMonthDay;
    readonly calendarId: string;
    readonly monthCode: string;
    readonly day: number;
    with(d: { month?: number; monthCode?: string; day?: number }, options?: AssignmentOptions): PlainMonthDay;
    equals(other: PlainMonthDay | { month?: number; monthCode?: string; day: number } | string): boolean;
    toPlainDate(year: { year: number }): PlainDate;
    toString(options?: ShowCalendarOption): string;
    toLocaleString(locales?: string | string[], options?: Intl.DateTimeFormatOptions): string;
    toJSON(): string;
  }

  namespace Now {
    function instant(): Instant;
    /** The device's time zone: `"America/Los_Angeles"`. */
    function timeZoneId(): string;
    function zonedDateTimeISO(timeZone?: TimeZoneLike): ZonedDateTime;
    function plainDateTimeISO(timeZone?: TimeZoneLike): PlainDateTime;
    function plainDateISO(timeZone?: TimeZoneLike): PlainDate;
    function plainTimeISO(timeZone?: TimeZoneLike): PlainTime;
  }
}
