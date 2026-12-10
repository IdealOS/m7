// Intl's ECMA-402 classes, on app-host's ICU4X formatters (src/intl). Evaluated
// on the first touch of `Intl` (or toLocaleString, or localeCompare), never
// before; it's a function of `native`, the Rust side, and returns
// `{Intl, date, number, compare}`: the global, and what the prelude's
// Date/Number/String.prototype methods call.
//
// Each object here keeps only its resolved options; the formatting itself is
// native, by key (the JSON of the kind, locale and options), so a formatter built
// once is shared by every object with the same options.
(native) => {
  "use strict";
  const defaults = JSON.parse(native.defaults());

  // ---- locales and options -------------------------------------------------

  function canonicalize(locales) {
    if (locales === undefined) return [];
    const list = typeof locales === "string" ? [locales] : Array.from(locales);
    const out = [];
    for (const tag of list) {
      if (typeof tag !== "string" && typeof tag !== "object") throw new TypeError("locale must be a string");
      const c = native.canonicalLocale(String(tag));
      if (!c) throw new RangeError(`Incorrect locale information provided: ${tag}`);
      if (!out.includes(c)) out.push(c);
    }
    return out;
  }
  // ICU4X falls back within its data (de-AT → de → root), so every well-formed
  // locale is "supported": the first one asked for wins.
  const resolveLocale = (locales) => canonicalize(locales)[0] ?? defaults.locale;

  function options(o) {
    if (o === undefined) return {};
    if (o === null) throw new TypeError("options must be an object");
    return Object(o);
  }
  function pick(o, name, allowed, fallback) {
    let v = o[name];
    if (v === undefined) return fallback;
    if (allowed === Boolean) return Boolean(v);
    v = String(v);
    if (allowed && !allowed.includes(v)) throw new RangeError(`Value ${v} out of range for option ${name}`);
    return v;
  }
  function pickNumber(o, name, min, max, fallback) {
    const v = o[name];
    if (v === undefined) return fallback;
    const n = Number(v);
    if (!Number.isFinite(n) || n < min || n > max) throw new RangeError(`${name} value is out of range.`);
    return Math.floor(n);
  }
  const key = (kind, locale, o) => JSON.stringify([kind, locale, o]);
  // Each object's internals (its key, digit options...), out of reach of apps.
  const slots = new WeakMap();
  const slot = (o, kind) => {
    const s = slots.get(o);
    if (!s || s.kind !== kind) throw new TypeError(`not an Intl.${kind}`);
    return s;
  };
  const parts = (json) => JSON.parse(json);
  // `format` and `compare` are getters returning a bound function, as in ECMA-402.
  function boundGetter(proto, name, fn) {
    const cache = new WeakMap();
    Object.defineProperty(proto, name, {
      configurable: true,
      get() {
        let f = cache.get(this);
        if (!f) cache.set(this, (f = fn.bind(this)));
        return f;
      },
    });
  }
  function extensionOf(locale, k) {
    const m = new RegExp(`-u-(?:.*-)?${k}-([a-z0-9]{3,8})`).exec(locale);
    return m ? m[1] : undefined;
  }
  const supportedLocalesOf = (locales) => canonicalize(locales);

  // ---- numbers as decimal strings -------------------------------------------

  /** `s` (which may be in exponent notation) as plain decimal digits. */
  function plain(s) {
    const m = /^(-?)(\d+)(?:\.(\d*))?e([+-]\d+)$/.exec(s);
    if (!m) return s;
    const [, sign, int, frac = "", exp] = m;
    const digits = int + frac;
    let point = int.length + Number(exp);
    if (point <= 0) return `${sign}0.${"0".repeat(-point)}${digits}`;
    if (point >= digits.length) return sign + digits + "0".repeat(point - digits.length);
    return `${sign}${digits.slice(0, point)}.${digits.slice(point)}`;
  }
  /** Drop trailing fraction zeros while more than `keep` fraction digits remain. */
  function trimFraction(s, keep) {
    const dot = s.indexOf(".");
    if (dot < 0) return keep > 0 ? `${s}.${"0".repeat(keep)}` : s;
    let end = s.length;
    while (end - dot - 1 > keep && s[end - 1] === "0") end--;
    let out = s.slice(0, end);
    if (out.endsWith(".")) out = out.slice(0, -1);
    const have = out.includes(".") ? out.length - out.indexOf(".") - 1 : 0;
    if (have < keep) out += (have === 0 ? "." : "") + "0".repeat(keep - have);
    return out;
  }
  /** `x` rounded as the digit options say, as a decimal string for ICU4X. */
  function decimalString(x, d) {
    let s;
    if (d.maximumSignificantDigits !== undefined) {
      s = plain(x.toPrecision(d.maximumSignificantDigits));
      // Trim to the minimum significant digits.
      const sig = (t) => t.replace(/^-?0*\.?0*/, "").replace(".", "").length;
      while (s.includes(".") && s.endsWith("0") && sig(s) > d.minimumSignificantDigits) s = s.slice(0, -1);
      if (s.endsWith(".")) s = s.slice(0, -1);
    } else {
      s = trimFraction(plain(x.toFixed(d.maximumFractionDigits)), d.minimumFractionDigits);
    }
    if (Object.is(x, -0) || (x < 0 && !s.startsWith("-"))) s = `-${s}`;
    const neg = s.startsWith("-");
    let [int, frac] = (neg ? s.slice(1) : s).split(".");
    if (int.length < d.minimumIntegerDigits) int = "0".repeat(d.minimumIntegerDigits - int.length) + int;
    return (neg ? "-" : "") + int + (frac !== undefined ? `.${frac}` : "");
  }
  function digitOptions(o, minFD, maxFD) {
    const d = { minimumIntegerDigits: pickNumber(o, "minimumIntegerDigits", 1, 21, 1) };
    const minSD = pickNumber(o, "minimumSignificantDigits", 1, 21, undefined);
    const maxSD = pickNumber(o, "maximumSignificantDigits", 1, 21, undefined);
    if (minSD !== undefined || maxSD !== undefined) {
      d.minimumSignificantDigits = minSD ?? 1;
      d.maximumSignificantDigits = maxSD ?? 21;
      if (d.maximumSignificantDigits < d.minimumSignificantDigits) throw new RangeError("maximumSignificantDigits is out of range.");
      return d;
    }
    const min = pickNumber(o, "minimumFractionDigits", 0, 100, undefined);
    const max = pickNumber(o, "maximumFractionDigits", 0, 100, undefined);
    d.minimumFractionDigits = min ?? Math.min(minFD, max ?? minFD);
    d.maximumFractionDigits = max ?? Math.max(maxFD, d.minimumFractionDigits);
    if (d.maximumFractionDigits < d.minimumFractionDigits) throw new RangeError("maximumFractionDigits value is out of range.");
    return d;
  }

  // ---- DateTimeFormat ---------------------------------------------------------

  const DATE = ["weekday", "era", "year", "month", "day"];
  const TIME = ["hour", "minute", "second", "fractionalSecondDigits"];
  const COMPONENTS = {
    weekday: ["narrow", "short", "long"],
    era: ["narrow", "short", "long"],
    year: ["2-digit", "numeric"],
    month: ["2-digit", "numeric", "narrow", "short", "long"],
    day: ["2-digit", "numeric"],
    hour: ["2-digit", "numeric"],
    minute: ["2-digit", "numeric"],
    second: ["2-digit", "numeric"],
    timeZoneName: ["short", "long", "shortOffset", "longOffset", "shortGeneric", "longGeneric"],
  };
  const STYLES = ["full", "long", "medium", "short"];

  class DateTimeFormat {
    constructor(locales, opts, required = "any", fill = "date") {
      const o = options(opts);
      const locale = resolveLocale(locales);
      const r = {};
      let zone = o.timeZone === undefined ? defaults.timeZone : String(o.timeZone);
      const z = native.canonicalZone(zone);
      if (!z) throw new RangeError(`Invalid time zone specified: ${zone}`);
      r.timeZone = z;
      const hour12 = o.hour12 === undefined ? undefined : Boolean(o.hour12);
      let hourCycle = pick(o, "hourCycle", ["h11", "h12", "h23", "h24"], extensionOf(locale, "hc"));
      if (hour12 !== undefined) hourCycle = hour12 ? "h12" : "h23";
      for (const [name, allowed] of Object.entries(COMPONENTS)) {
        const v = pick(o, name, allowed, undefined);
        if (v !== undefined) r[name] = v;
      }
      const fsd = pickNumber(o, "fractionalSecondDigits", 1, 3, undefined);
      if (fsd !== undefined) r.fractionalSecondDigits = fsd;
      const dateStyle = pick(o, "dateStyle", STYLES, undefined);
      const timeStyle = pick(o, "timeStyle", STYLES, undefined);
      if (dateStyle || timeStyle) {
        if (Object.keys(r).some((k) => k !== "timeZone")) {
          throw new TypeError("dateStyle and timeStyle can't be used with date or time components");
        }
        if (required === "date" && timeStyle && !dateStyle) throw new TypeError("toLocaleDateString can't take a timeStyle");
        if (required === "time" && dateStyle && !timeStyle) throw new TypeError("toLocaleTimeString can't take a dateStyle");
        if (dateStyle) r.dateStyle = dateStyle;
        if (timeStyle) r.timeStyle = timeStyle;
      } else {
        const hasDate = DATE.some((k) => r[k] !== undefined);
        const hasTime = TIME.some((k) => r[k] !== undefined);
        const need =
          (required === "date" && !hasDate) ||
          (required === "time" && !hasTime) ||
          (required === "any" && !hasDate && !hasTime);
        if (need && (fill === "date" || fill === "all")) Object.assign(r, { year: "numeric", month: "numeric", day: "numeric" });
        if (need && (fill === "time" || fill === "all")) Object.assign(r, { hour: "numeric", minute: "numeric", second: "numeric" });
      }
      if (hourCycle && (r.hour || r.timeStyle)) r.hourCycle = hourCycle;
      const s = {
        kind: "DateTimeFormat",
        key: key("DateTimeFormat", locale, r),
        resolved: { locale, calendar: "gregory", numberingSystem: extensionOf(locale, "nu") ?? "latn", ...r },
      };
      native.format(s.key, 0, 0); // build it now, so bad options throw here
      slots.set(this, s);
    }
    formatToParts(date) {
      return parts(native.parts(slot(this, "DateTimeFormat").key, time(date), 0));
    }
    resolvedOptions() {
      return { ...slot(this, "DateTimeFormat").resolved };
    }
    static supportedLocalesOf(locales) {
      return supportedLocalesOf(locales);
    }
  }
  function time(date) {
    const t = date === undefined ? Date.now() : Number(date);
    if (!Number.isFinite(t)) throw new RangeError("Invalid time value");
    return t;
  }
  boundGetter(DateTimeFormat.prototype, "format", function (date) {
    return native.format(slot(this, "DateTimeFormat").key, time(date), 0);
  });

  // ---- NumberFormat -----------------------------------------------------------

  // Currencies with other than two minor digits (ISO 4217); the rest have two.
  const CURRENCY_DIGITS = { BHD: 3, BIF: 0, CLP: 0, DJF: 0, GNF: 0, IQD: 3, ISK: 0, JOD: 3, JPY: 0, KMF: 0, KRW: 0, KWD: 3, LYD: 3, OMR: 3, PYG: 0, RWF: 0, TND: 3, UGX: 0, VND: 0, VUV: 0, XAF: 0, XOF: 0, XPF: 0 };

  class NumberFormat {
    constructor(locales, opts) {
      const o = options(opts);
      const locale = resolveLocale(locales);
      const style = pick(o, "style", ["decimal", "percent", "currency", "unit"], "decimal");
      if (style === "unit") throw new RangeError("style: \"unit\" isn't supported yet");
      const r = { style };
      let minFD = 0;
      let maxFD = style === "percent" ? 0 : 3;
      if (style === "currency") {
        if (o.currency === undefined) throw new TypeError("Currency code is required with currency style.");
        const c = String(o.currency).toUpperCase();
        if (!/^[A-Z]{3}$/.test(c)) throw new RangeError(`Invalid currency code : ${o.currency}`);
        r.currency = c;
        r.currencyDisplay = pick(o, "currencyDisplay", ["code", "symbol", "narrowSymbol", "name"], "symbol");
        if (r.currencyDisplay === "name") r.currencyDisplay = "code";
        minFD = maxFD = CURRENCY_DIGITS[c] ?? 2;
      }
      const notation = pick(o, "notation", ["standard", "scientific", "engineering", "compact"], "standard");
      if (notation !== "standard") throw new RangeError(`notation: "${notation}" isn't supported yet`);
      const nu = pick(o, "numberingSystem", undefined, extensionOf(locale, "nu"));
      if (nu) r.numberingSystem = nu;
      let grouping = o.useGrouping;
      if (grouping === undefined) grouping = "auto";
      else if (grouping === true || grouping === "true") grouping = "always";
      else if (grouping === false || grouping === "false") grouping = "false";
      else grouping = pick(o, "useGrouping", ["always", "auto", "min2"], "auto");
      r.useGrouping = grouping;
      r.signDisplay = pick(o, "signDisplay", ["auto", "never", "always", "exceptZero", "negative"], "auto");
      const digits = digitOptions(o, minFD, maxFD);
      const s = {
        kind: "NumberFormat",
        key: key("NumberFormat", locale, r),
        digits,
        percent: style === "percent",
        resolved: {
          locale,
          numberingSystem: nu ?? "latn",
          ...r,
          notation,
          ...digits,
          useGrouping: grouping === "false" ? false : grouping,
        },
      };
      native.format(s.key, "0", 0);
      slots.set(this, s);
    }
    formatToParts(x) {
      const s = slot(this, "NumberFormat");
      const d = numberString(s, x);
      if (d === undefined) return [{ type: Number.isNaN(Number(x)) ? "nan" : "infinity", value: special(x) }];
      return parts(native.parts(s.key, d, 0));
    }
    resolvedOptions() {
      return { ...slot(this, "NumberFormat").resolved };
    }
    static supportedLocalesOf(locales) {
      return supportedLocalesOf(locales);
    }
  }
  /** `x` as the decimal string a NumberFormat formats; undefined for NaN and ±∞. */
  function numberString(s, x) {
    const n = Number(x);
    if (!Number.isFinite(n)) return undefined;
    return decimalString(s.percent ? n * 100 : n, s.digits);
  }
  const special = (x) => (Number.isNaN(Number(x)) ? "NaN" : Number(x) < 0 ? "-∞" : "∞");
  boundGetter(NumberFormat.prototype, "format", function (x) {
    const s = slot(this, "NumberFormat");
    const d = numberString(s, x);
    return d === undefined ? special(x) : native.format(s.key, d, 0);
  });

  // ---- PluralRules ------------------------------------------------------------

  class PluralRules {
    #key;
    #digits;
    #resolved;
    constructor(locales, opts) {
      const o = options(opts);
      const locale = resolveLocale(locales);
      const type = pick(o, "type", ["cardinal", "ordinal"], "cardinal");
      this.#digits = digitOptions(o, 0, 3);
      this.#key = key("PluralRules", locale, { type });
      this.#resolved = { locale, type, ...this.#digits };
      native.categories(this.#key);
    }
    select(n) {
      const x = Number(n);
      if (!Number.isFinite(x)) return "other";
      return native.format(this.#key, decimalString(Math.abs(x), this.#digits), 0);
    }
    resolvedOptions() {
      return { ...this.#resolved, pluralCategories: JSON.parse(native.categories(this.#key)) };
    }
    static supportedLocalesOf(locales) {
      return supportedLocalesOf(locales);
    }
  }

  // ---- Collator ---------------------------------------------------------------

  class Collator {
    constructor(locales, opts) {
      const o = options(opts);
      const locale = resolveLocale(locales);
      const usage = pick(o, "usage", ["sort", "search"], "sort");
      const kn = extensionOf(locale, "kn");
      const numeric = o.numeric === undefined ? (kn === undefined ? false : kn !== "false") : Boolean(o.numeric);
      const caseFirst = pick(o, "caseFirst", ["upper", "lower", "false"], extensionOf(locale, "kf") ?? "false");
      const sensitivity = pick(o, "sensitivity", ["base", "accent", "case", "variant"], "variant");
      const ignorePunctuation = pick(o, "ignorePunctuation", Boolean, false);
      const r = { sensitivity, ignorePunctuation, numeric, caseFirst };
      const s = { kind: "Collator", key: key("Collator", locale, r), resolved: { locale, usage, collation: "default", ...r } };
      native.compare(s.key, "", "");
      slots.set(this, s);
    }
    resolvedOptions() {
      return { ...slot(this, "Collator").resolved };
    }
    static supportedLocalesOf(locales) {
      return supportedLocalesOf(locales);
    }
  }
  boundGetter(Collator.prototype, "compare", function (a, b) {
    return native.compare(slot(this, "Collator").key, String(a), String(b));
  });

  // ---- RelativeTimeFormat -----------------------------------------------------

  const UNITS = ["second", "minute", "hour", "day", "week", "month", "quarter", "year"];
  class RelativeTimeFormat {
    #locale;
    #o;
    constructor(locales, opts) {
      const o = options(opts);
      this.#locale = resolveLocale(locales);
      this.#o = {
        style: pick(o, "style", ["long", "short", "narrow"], "long"),
        numeric: pick(o, "numeric", ["always", "auto"], "always"),
      };
      native.format(this.#keyFor("second"), "1", 0);
    }
    #keyFor(unit) {
      const u = String(unit).replace(/s$/, "");
      if (!UNITS.includes(u)) throw new RangeError(`Invalid unit argument for format() '${unit}'`);
      return key("RelativeTimeFormat", this.#locale, { ...this.#o, unit: u });
    }
    #value(v) {
      const x = Number(v);
      if (!Number.isFinite(x)) throw new RangeError("Invalid number value");
      return decimalString(x, { minimumIntegerDigits: 1, minimumFractionDigits: 0, maximumFractionDigits: 3 });
    }
    format(value, unit) {
      return native.format(this.#keyFor(unit), this.#value(value), 0);
    }
    formatToParts(value, unit) {
      return parts(native.parts(this.#keyFor(unit), this.#value(value), 0));
    }
    resolvedOptions() {
      return { locale: this.#locale, ...this.#o, numberingSystem: "latn" };
    }
    static supportedLocalesOf(locales) {
      return supportedLocalesOf(locales);
    }
  }

  // ---- ListFormat -------------------------------------------------------------

  class ListFormat {
    #key;
    #resolved;
    constructor(locales, opts) {
      const o = options(opts);
      const locale = resolveLocale(locales);
      const r = {
        type: pick(o, "type", ["conjunction", "disjunction", "unit"], "conjunction"),
        style: pick(o, "style", ["long", "short", "narrow"], "long"),
      };
      this.#key = key("ListFormat", locale, r);
      this.#resolved = { locale, ...r };
      native.format(this.#key, "[]", 0);
    }
    #items(list) {
      const items = list === undefined ? [] : Array.from(list);
      for (const i of items) if (typeof i !== "string") throw new TypeError("ListFormat formats strings");
      return JSON.stringify(items);
    }
    format(list) {
      return native.format(this.#key, this.#items(list), 0);
    }
    formatToParts(list) {
      return parts(native.parts(this.#key, this.#items(list), 0));
    }
    resolvedOptions() {
      return { ...this.#resolved };
    }
    static supportedLocalesOf(locales) {
      return supportedLocalesOf(locales);
    }
  }

  const Intl = {
    DateTimeFormat,
    NumberFormat,
    PluralRules,
    Collator,
    RelativeTimeFormat,
    ListFormat,
    getCanonicalLocales: (locales) => canonicalize(locales),
  };
  Object.defineProperty(Intl, Symbol.toStringTag, { value: "Intl", configurable: true });

  // ---- what Date / Number / String.prototype call --------------------------

  // The no-argument formatters, made once (sorting with localeCompare calls it
  // thousands of times).
  const plainOnes = new Map();
  const plainOne = (name, make) => {
    let f = plainOnes.get(name);
    if (!f) plainOnes.set(name, (f = make()));
    return f;
  };
  return {
    Intl,
    /** Date.prototype.toLocale{,Date,Time}String: `required` is any / date / time. */
    date(t, locales, opts, required, fill) {
      if (Number.isNaN(t)) return "Invalid Date";
      const f =
        locales === undefined && opts === undefined
          ? plainOne(`date-${required}`, () => new DateTimeFormat(undefined, undefined, required, fill))
          : new DateTimeFormat(locales, opts, required, fill);
      return f.format(t);
    },
    number(x, locales, opts) {
      const f = locales === undefined && opts === undefined ? plainOne("number", () => new NumberFormat()) : new NumberFormat(locales, opts);
      return f.format(x);
    },
    compare(a, b, locales, opts) {
      const f = locales === undefined && opts === undefined ? plainOne("collator", () => new Collator()) : new Collator(locales, opts);
      return f.compare(a, b);
    },
  };
};
