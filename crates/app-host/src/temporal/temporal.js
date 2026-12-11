// Temporal's classes, over src/temporal/ops.rs (temporal_rs). Evaluated the
// first time an app touches `Temporal` (see prelude.js), with the native object
// mod.rs makes. Each instance keeps its value as the string ops.rs gave it, and
// all its fields, so getters cost nothing; each method is one native call.
(native) => {
  "use strict";
  const slots = new WeakMap();
  const call = (op, ...args) => JSON.parse(native.call(op, JSON.stringify(args)));
  const slot = (o, kind) => {
    const v = slots.get(o);
    if (!v || (kind && v.k !== kind)) throw new TypeError(`not a Temporal.${kind ?? "object"}`);
    return v;
  };
  /** A value's fields, fetched the first time a getter needs them. */
  const fieldsOf = (v) => v.f ?? (v.f = call("fields", { k: v.k, s: v.s }));
  const classes = {};
  /** A value from ops.rs as an instance of its class; anything else as is. */
  const wrap = (v) => {
    if (v === null || typeof v !== "object" || typeof v.k !== "string") return v;
    const o = Object.create(classes[v.k].prototype);
    slots.set(o, v);
    return o;
  };
  const run = (op, ...args) => wrap(call(op, ...args));

  // ToIntegerWithTruncation.
  const int = (v, what) => {
    const n = Number(v);
    if (!Number.isFinite(n)) throw new RangeError(`${what} must be a finite number`);
    return Math.trunc(n) + 0;
  };
  const optInt = (v, what) => (v === undefined ? undefined : int(v, what));

  const BAG_INTS = [
    "year", "month", "day", "eraYear", "hour", "minute", "second", "millisecond", "microsecond", "nanosecond",
    "years", "months", "weeks", "days", "hours", "minutes", "seconds", "milliseconds", "microseconds", "nanoseconds",
  ];
  const calendarId = (c) => {
    if (c === undefined) return undefined;
    const s = slots.get(c);
    if (s) return fieldsOf(s).calendarId ?? "iso8601";
    if (typeof c !== "string") throw new TypeError("a calendar is a string");
    return c;
  };
  const zoneId = (z) => {
    if (z === undefined) return undefined;
    const s = slots.get(z);
    if (s?.k === "ZonedDateTime") return s.s.split(" ")[1];
    if (typeof z !== "string") throw new TypeError("a time zone is a string");
    return z;
  };
  /** An argument as ops.rs takes it: a Temporal object, a string or a bag. */
  const item = (x) => {
    const s = slots.get(x);
    if (s) return { k: s.k, s: s.s };
    if (typeof x === "string") return { str: x };
    if (x === null || typeof x !== "object") throw new TypeError("expected a Temporal object, a string or an object");
    const bag = {};
    let any = false;
    for (const key of BAG_INTS) {
      const v = x[key];
      if (v !== undefined) {
        bag[key] = int(v, key);
        any = true;
      }
    }
    for (const key of ["monthCode", "era", "offset"]) {
      const v = x[key];
      if (v !== undefined) {
        bag[key] = String(v);
        any = true;
      }
    }
    if (x.calendar !== undefined) bag.calendar = calendarId(x.calendar);
    if (x.timeZone !== undefined) bag.timeZone = zoneId(x.timeZone);
    if (!any) throw new TypeError("the object has none of the fields needed");
    return { bag };
  };
  const STRING_OPTIONS = [
    "overflow", "disambiguation", "offset", "largestUnit", "smallestUnit", "roundingMode", "unit",
    "calendarName", "timeZoneName",
  ];
  /** Options as ops.rs takes them. `key` makes a string the value of that option. */
  const options = (o, key) => {
    if (o === undefined) return {};
    if (typeof o === "string" && key) return { [key]: o };
    if (o === null || typeof o !== "object") throw new TypeError("options must be an object");
    const out = {};
    for (const k of STRING_OPTIONS) if (o[k] !== undefined) out[k] = String(o[k]);
    if (o.roundingIncrement !== undefined) out.roundingIncrement = Number(o.roundingIncrement);
    if (o.fractionalSecondDigits !== undefined) {
      const d = o.fractionalSecondDigits;
      out.fractionalSecondDigits = d === "auto" ? "auto" : typeof d === "number" ? d : String(d);
    }
    if (o.timeZone !== undefined) out.timeZone = zoneId(o.timeZone);
    if (o.relativeTo !== undefined) out.relativeTo = item(o.relativeTo);
    return out;
  };

  // toLocaleString, through Intl (src/intl): the value as a moment, and the
  // fields that make sense for its type unless the options name some.
  const utc = (f) => {
    const d = new Date(0);
    d.setUTCFullYear(f.year ?? 1972, (f.month ?? 1) - 1, f.day ?? 1);
    d.setUTCHours(f.hour ?? 0, f.minute ?? 0, f.second ?? 0, f.millisecond ?? 0);
    return d.getTime();
  };
  const FIELDS = ["weekday", "era", "year", "month", "day", "dayPeriod", "hour", "minute", "second", "fractionalSecondDigits", "dateStyle", "timeStyle"];
  const DATE = { year: "numeric", month: "numeric", day: "numeric" };
  const TIME = { hour: "numeric", minute: "numeric", second: "numeric" };
  const locale = (ms, locales, opts, defaults, zone) => {
    const o = { ...(opts ?? {}) };
    if (!FIELDS.some((k) => o[k] !== undefined)) Object.assign(o, defaults);
    if (zone !== undefined) o.timeZone = zone;
    return new Intl.DateTimeFormat(locales, o).format(ms);
  };

  /**
   * A class: `kind`, its constructor's native op and how to make its
   * arguments, its getters (fields ops.rs gives), and its methods.
   */
  const define = (kind, ctor, getters, methods, statics) => {
    const C = function (...args) {
      if (new.target === undefined) throw new TypeError(`Temporal.${kind} must be called with new`);
      const v = call(`${kind}.new`, ...ctor(...args));
      slots.set(this, v);
    };
    Object.defineProperty(C, "name", { value: kind });
    const proto = C.prototype;
    for (const g of getters) {
      Object.defineProperty(proto, g, {
        get() {
          const v = fieldsOf(slot(this, kind))[g];
          return v === null ? undefined : v;
        },
        configurable: true,
      });
    }
    for (const [name, fn] of Object.entries(methods)) {
      Object.defineProperty(proto, name, { value: fn, writable: true, configurable: true });
    }
    for (const [name, fn] of Object.entries(statics)) {
      Object.defineProperty(C, name, { value: fn, writable: true, configurable: true });
    }
    Object.defineProperty(proto, Symbol.toStringTag, { value: `Temporal.${kind}`, configurable: true });
    Object.defineProperty(proto, "valueOf", {
      value() {
        throw new TypeError(`use compare() or equals() to compare Temporal.${kind}`);
      },
      writable: true,
      configurable: true,
    });
    Object.defineProperty(proto, "toJSON", {
      value() {
        return this.toString();
      },
      writable: true,
      configurable: true,
    });
    classes[kind] = C;
    return C;
  };

  const self = (o, kind) => slot(o, kind).s;
  const accessors = (C, getters) => {
    for (const [name, get] of Object.entries(getters)) Object.defineProperty(C.prototype, name, { get, configurable: true });
  };
  // The usual methods: from, compare, equals, add, subtract, until, since, with.
  const common = (kind) => ({
    methods: {
      equals(other) {
        return self(this, kind) === slot(classes[kind].from(other), kind).s;
      },
      add(d, o) {
        return run(`${kind}.add`, self(this, kind), item(d), options(o));
      },
      subtract(d, o) {
        return run(`${kind}.subtract`, self(this, kind), item(d), options(o));
      },
      until(other, o) {
        return run(`${kind}.until`, self(this, kind), item(other), options(o));
      },
      since(other, o) {
        return run(`${kind}.since`, self(this, kind), item(other), options(o));
      },
      with(bag, o) {
        if (slots.has(bag) || typeof bag !== "object" || bag === null) throw new TypeError("with() takes a plain object");
        if (bag.calendar !== undefined || bag.timeZone !== undefined) throw new TypeError("with() can't change the calendar or time zone");
        return run(`${kind}.with`, self(this, kind), item(bag), options(o));
      },
    },
    statics: {
      from(x, o) {
        return run(`${kind}.from`, item(x), options(o));
      },
      compare(a, b) {
        return call(`${kind}.compare`, item(a), item(b));
      },
    },
  });

  const DATE_FIELDS = [
    "calendarId", "year", "month", "monthCode", "day", "dayOfWeek", "dayOfYear", "weekOfYear", "yearOfWeek",
    "daysInWeek", "daysInMonth", "daysInYear", "monthsInYear", "inLeapYear", "era", "eraYear",
  ];
  const TIME_FIELDS = ["hour", "minute", "second", "millisecond", "microsecond", "nanosecond"];
  const t = (n) => optInt(n, "time") ?? 0;

  {
    const c = common("PlainDate");
    define(
      "PlainDate",
      (y, m, d, cal) => [int(y, "year"), int(m, "month"), int(d, "day"), calendarId(cal) ?? "iso8601"],
      DATE_FIELDS,
      {
        ...c.methods,
        withCalendar(cal) {
          return run("PlainDate.withCalendar", self(this, "PlainDate"), calendarId(cal));
        },
        toPlainDateTime(time) {
          return run("PlainDate.toPlainDateTime", self(this, "PlainDate"), time === undefined ? null : item(time));
        },
        toZonedDateTime(o) {
          const opts = typeof o === "string" ? { timeZone: o } : o;
          if (opts?.timeZone === undefined) throw new TypeError("toZonedDateTime needs a timeZone");
          const time = opts.plainTime === undefined ? null : item(opts.plainTime);
          return run("PlainDate.toZonedDateTime", self(this, "PlainDate"), zoneId(opts.timeZone), time);
        },
        toPlainYearMonth() {
          return run("PlainDate.toPlainYearMonth", self(this, "PlainDate"));
        },
        toPlainMonthDay() {
          return run("PlainDate.toPlainMonthDay", self(this, "PlainDate"));
        },
        toString(o) {
          return call("PlainDate.toString", self(this, "PlainDate"), options(o));
        },
        toLocaleString(locales, o) {
          return locale(utc(fieldsOf(slot(this, "PlainDate"))), locales, o, DATE, "UTC");
        },
      },
      c.statics,
    );
  }

  {
    const c = common("PlainTime");
    define(
      "PlainTime",
      (h, mi, s, ms, us, ns) => [t(h), t(mi), t(s), t(ms), t(us), t(ns)],
      TIME_FIELDS,
      {
        ...c.methods,
        round(o) {
          return run("PlainTime.round", self(this, "PlainTime"), options(o, "smallestUnit"));
        },
        toString(o) {
          return call("PlainTime.toString", self(this, "PlainTime"), options(o));
        },
        toLocaleString(locales, o) {
          return locale(utc(fieldsOf(slot(this, "PlainTime"))), locales, o, TIME, "UTC");
        },
      },
      c.statics,
    );
  }

  {
    const c = common("PlainDateTime");
    define(
      "PlainDateTime",
      (y, m, d, h, mi, s, ms, us, ns, cal) => [
        int(y, "year"), int(m, "month"), int(d, "day"), t(h), t(mi), t(s), t(ms), t(us), t(ns),
        calendarId(cal) ?? "iso8601",
      ],
      [...DATE_FIELDS, ...TIME_FIELDS],
      {
        ...c.methods,
        round(o) {
          return run("PlainDateTime.round", self(this, "PlainDateTime"), options(o, "smallestUnit"));
        },
        withPlainTime(time) {
          return run("PlainDateTime.withPlainTime", self(this, "PlainDateTime"), time === undefined ? null : item(time));
        },
        withCalendar(cal) {
          return run("PlainDateTime.withCalendar", self(this, "PlainDateTime"), calendarId(cal));
        },
        toZonedDateTime(zone, o) {
          return run("PlainDateTime.toZonedDateTime", self(this, "PlainDateTime"), zoneId(zone), options(o));
        },
        toPlainDate() {
          return run("PlainDateTime.toPlainDate", self(this, "PlainDateTime"));
        },
        toPlainTime() {
          return run("PlainDateTime.toPlainTime", self(this, "PlainDateTime"));
        },
        toString(o) {
          return call("PlainDateTime.toString", self(this, "PlainDateTime"), options(o));
        },
        toLocaleString(locales, o) {
          return locale(utc(fieldsOf(slot(this, "PlainDateTime"))), locales, o, { ...DATE, ...TIME }, "UTC");
        },
      },
      c.statics,
    );
  }

  {
    const c = common("ZonedDateTime");
    define(
      "ZonedDateTime",
      (ns, zone, cal) => [String(BigInt(ns)), zoneId(zone), calendarId(cal) ?? "iso8601"],
      [...DATE_FIELDS, ...TIME_FIELDS, "timeZoneId", "offset", "offsetNanoseconds", "epochMilliseconds"],
      {
        ...c.methods,
        equals(other) {
          return self(this, "ZonedDateTime") === slot(classes.ZonedDateTime.from(other), "ZonedDateTime").s;
        },
        round(o) {
          return run("ZonedDateTime.round", self(this, "ZonedDateTime"), options(o, "smallestUnit"));
        },
        withPlainTime(time) {
          return run("ZonedDateTime.withPlainTime", self(this, "ZonedDateTime"), time === undefined ? null : item(time));
        },
        withTimeZone(zone) {
          return run("ZonedDateTime.withTimeZone", self(this, "ZonedDateTime"), zoneId(zone));
        },
        withCalendar(cal) {
          return run("ZonedDateTime.withCalendar", self(this, "ZonedDateTime"), calendarId(cal));
        },
        startOfDay() {
          return run("ZonedDateTime.startOfDay", self(this, "ZonedDateTime"));
        },
        getTimeZoneTransition(o) {
          const direction = typeof o === "string" ? o : o?.direction;
          return run("ZonedDateTime.getTimeZoneTransition", self(this, "ZonedDateTime"), direction ?? null);
        },
        toInstant() {
          return run("ZonedDateTime.toInstant", self(this, "ZonedDateTime"));
        },
        toPlainDate() {
          return run("ZonedDateTime.toPlainDate", self(this, "ZonedDateTime"));
        },
        toPlainTime() {
          return run("ZonedDateTime.toPlainTime", self(this, "ZonedDateTime"));
        },
        toPlainDateTime() {
          return run("ZonedDateTime.toPlainDateTime", self(this, "ZonedDateTime"));
        },
        toString(o) {
          return call("ZonedDateTime.toString", self(this, "ZonedDateTime"), options(o));
        },
        toLocaleString(locales, o) {
          const f = fieldsOf(slot(this, "ZonedDateTime"));
          return locale(f.epochMilliseconds, locales, o, { ...DATE, ...TIME, timeZoneName: "short" }, f.timeZoneId);
        },
      },
      c.statics,
    );
    accessors(classes.ZonedDateTime, {
      epochNanoseconds() {
        return BigInt(slot(this, "ZonedDateTime").s.split(" ")[0]);
      },
      hoursInDay() {
        return call("ZonedDateTime.hoursInDay", self(this, "ZonedDateTime"));
      },
    });
  }

  {
    const C = define(
      "Instant",
      (ns) => [String(BigInt(ns))],
      ["epochMilliseconds"],
      {
        equals(other) {
          return self(this, "Instant") === slot(classes.Instant.from(other), "Instant").s;
        },
        add(d) {
          return run("Instant.add", self(this, "Instant"), item(d));
        },
        subtract(d) {
          return run("Instant.subtract", self(this, "Instant"), item(d));
        },
        until(other, o) {
          return run("Instant.until", self(this, "Instant"), item(other), options(o));
        },
        since(other, o) {
          return run("Instant.since", self(this, "Instant"), item(other), options(o));
        },
        round(o) {
          return run("Instant.round", self(this, "Instant"), options(o, "smallestUnit"));
        },
        toZonedDateTimeISO(zone) {
          return run("Instant.toZonedDateTimeISO", self(this, "Instant"), zoneId(zone));
        },
        toString(o) {
          return call("Instant.toString", self(this, "Instant"), options(o));
        },
        toLocaleString(locales, o) {
          return locale(fieldsOf(slot(this, "Instant")).epochMilliseconds, locales, o, { ...DATE, ...TIME });
        },
      },
      {
        from(x) {
          return run("Instant.from", item(x));
        },
        fromEpochMilliseconds(ms) {
          return run("Instant.fromEpochMilliseconds", Number(ms));
        },
        fromEpochNanoseconds(ns) {
          if (typeof ns !== "bigint") throw new TypeError("epoch nanoseconds are a BigInt");
          return run("Instant.new", String(ns));
        },
        compare(a, b) {
          const x = BigInt(slot(C.from(a), "Instant").s);
          const y = BigInt(slot(C.from(b), "Instant").s);
          return x < y ? -1 : x > y ? 1 : 0;
        },
      },
    );
    accessors(C, {
      epochNanoseconds() {
        return BigInt(slot(this, "Instant").s);
      },
    });
  }

  {
    const UNITS = ["years", "months", "weeks", "days", "hours", "minutes", "seconds", "milliseconds", "microseconds", "nanoseconds"];
    define(
      "Duration",
      (...n) => UNITS.map((u, i) => optInt(n[i], u) ?? 0),
      [...UNITS, "sign", "blank"],
      {
        with(bag) {
          return run("Duration.with", self(this, "Duration"), item(bag));
        },
        negated() {
          return run("Duration.negated", self(this, "Duration"));
        },
        abs() {
          return run("Duration.abs", self(this, "Duration"));
        },
        add(d) {
          return run("Duration.add", self(this, "Duration"), item(d));
        },
        subtract(d) {
          return run("Duration.subtract", self(this, "Duration"), item(d));
        },
        round(o) {
          return run("Duration.round", self(this, "Duration"), options(o, "smallestUnit"));
        },
        total(o) {
          return call("Duration.total", self(this, "Duration"), options(o, "unit"));
        },
        toString(o) {
          return call("Duration.toString", self(this, "Duration"), options(o));
        },
        // Intl.DurationFormat isn't there yet.
        toLocaleString() {
          return this.toString();
        },
      },
      {
        from(x) {
          return run("Duration.from", item(x));
        },
        compare(a, b, o) {
          return call("Duration.compare", item(a), item(b), options(o));
        },
      },
    );
  }

  {
    const c = common("PlainYearMonth");
    define(
      "PlainYearMonth",
      (y, m, cal, day) => [int(y, "year"), int(m, "month"), calendarId(cal) ?? "iso8601", optInt(day, "day") ?? null],
      ["calendarId", "year", "month", "monthCode", "daysInMonth", "daysInYear", "monthsInYear", "inLeapYear", "era", "eraYear"],
      {
        ...c.methods,
        toPlainDate(bag) {
          return run("PlainYearMonth.toPlainDate", self(this, "PlainYearMonth"), item(bag));
        },
        toString(o) {
          return call("PlainYearMonth.toString", self(this, "PlainYearMonth"), options(o));
        },
        toLocaleString(locales, o) {
          const f = fieldsOf(slot(this, "PlainYearMonth"));
          return locale(utc({ year: f.year, month: f.month }), locales, o, { year: "numeric", month: "numeric" }, "UTC");
        },
      },
      c.statics,
    );
  }

  {
    const c = common("PlainMonthDay");
    define(
      "PlainMonthDay",
      (m, d, cal, y) => [int(m, "month"), int(d, "day"), calendarId(cal) ?? "iso8601", optInt(y, "year") ?? null],
      ["calendarId", "monthCode", "day"],
      {
        equals: c.methods.equals,
        with: c.methods.with,
        toPlainDate(bag) {
          return run("PlainMonthDay.toPlainDate", self(this, "PlainMonthDay"), item(bag));
        },
        toString(o) {
          return call("PlainMonthDay.toString", self(this, "PlainMonthDay"), options(o));
        },
        toLocaleString(locales, o) {
          const f = fieldsOf(slot(this, "PlainMonthDay"));
          const month = Number(f.monthCode.slice(1, 3));
          return locale(utc({ year: 1972, month, day: f.day }), locales, o, { month: "numeric", day: "numeric" }, "UTC");
        },
      },
      { from: c.statics.from },
    );
  }

  const Now = {
    instant: () => run("Now.instant"),
    timeZoneId: () => call("Now.timeZoneId"),
    zonedDateTimeISO: (zone) => run("Now.zonedDateTimeISO", zone === undefined ? null : zoneId(zone)),
    plainDateTimeISO: (zone) => run("Now.plainDateTimeISO", zone === undefined ? null : zoneId(zone)),
    plainDateISO: (zone) => run("Now.plainDateISO", zone === undefined ? null : zoneId(zone)),
    plainTimeISO: (zone) => run("Now.plainTimeISO", zone === undefined ? null : zoneId(zone)),
  };
  Object.defineProperty(Now, Symbol.toStringTag, { value: "Temporal.Now" });

  const Temporal = { Now };
  for (const [k, C] of Object.entries(classes)) Temporal[k] = C;
  Object.defineProperty(Temporal, Symbol.toStringTag, { value: "Temporal" });
  return Temporal;
};
