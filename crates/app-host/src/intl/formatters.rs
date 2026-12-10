//! The ICU4X formatter behind each `Intl` class, made from its key.
//!
//! A key is the JSON `[kind, locale, options]` that `intl.js` makes from a
//! formatter's resolved options, so the options here are already checked and
//! defaulted; what's left is choosing ICU4X's field sets and lengths. Options that
//! ECMA-402 spells as locale extensions (`hourCycle`, `numeric`, `caseFirst`) are
//! added to the locale as `-u-` keywords, which is how ICU4X takes them.

use fixed_decimal::{Decimal, SignDisplay};
use icu_calendar::Iso;
use icu_collator::options::{AlternateHandling, CaseLevel, CollatorOptions, Strength};
use icu_collator::{Collator, CollatorBorrowed};
use icu_datetime::DateTimeFormatter;
use icu_datetime::fieldbag::{DateTimeFieldBag, field};
use icu_datetime::fieldsets::builder::{DateFields, FieldSetBuilder, ZoneStyle};
use icu_datetime::fieldsets::enums::CompositeFieldSet;
use icu_datetime::options::{Length, TimePrecision};
use icu_decimal::DecimalFormatter;
use icu_decimal::options::{DecimalFormatterOptions, GroupingStrategy};
use icu_experimental::dimension::currency::CurrencyType;
use icu_experimental::dimension::currency::formatter::CurrencyFormatter;
use icu_experimental::dimension::currency::options::CurrencyFormatterOptions;
use icu_experimental::dimension::percent::formatter::PercentFormatter;
use icu_experimental::relativetime::{RelativeTimeFormatter, RelativeTimeFormatterOptions, options::Numeric};
use icu_list::ListFormatter;
use icu_list::options::{ListFormatterOptions, ListLength};
use icu_locale_core::Locale;
use icu_plurals::{PluralCategory, PluralRules};
use icu_time::zone::{UtcOffset, ZoneNameTimestamp};
use icu_time::{TimeZone, ZonedDateTime};
use serde_json::Value;
use writeable::{Part, Writeable};

use super::parts::{parts, to_json};

/// One `Intl` object's ICU4X side.
pub enum Formatter {
    DateTime { fmt: Box<DateTimeFormatter<CompositeFieldSet>>, zone: jiff::tz::TimeZone, id: TimeZone },
    Number(Box<Number>),
    Plural(PluralRules),
    Collator(CollatorBorrowed<'static>),
    Relative { fmt: Box<RelativeTimeFormatter>, unit: String },
    List(ListFormatter),
}

/// What `Intl.NumberFormat` formats with, by style.
pub enum Number {
    Decimal(DecimalFormatter, Option<SignDisplay>),
    Percent(PercentFormatter<DecimalFormatter>, Option<SignDisplay>),
    Currency(CurrencyFormatter<DecimalFormatter>, Option<SignDisplay>),
}

type Fail = String;

fn fail(e: impl std::fmt::Display) -> Fail {
    e.to_string()
}

/// `locale` with `-u-` keywords added (`[("hc", "h12")]`), parsed.
fn locale_with(locale: &str, keywords: &[(&str, Option<&str>)]) -> Result<Locale, Fail> {
    let mut tag = locale.to_owned();
    let extra: Vec<String> = keywords.iter().filter_map(|(k, v)| v.map(|v| format!("{k}-{v}"))).collect();
    if !extra.is_empty() {
        // Keywords of our own replace any the tag had.
        let base = tag.split("-u-").next().unwrap_or(&tag).to_owned();
        tag = format!("{base}-u-{}", extra.join("-"));
    }
    Locale::try_from_str(&tag).map_err(|e| format!("{tag}: {e}"))
}

fn s<'a>(o: &'a Value, k: &str) -> Option<&'a str> {
    o.get(k).and_then(Value::as_str)
}

impl Formatter {
    /// The formatter a key names.
    pub fn from_key(key: &str) -> Result<Self, Fail> {
        let (kind, locale, o): (String, String, Value) = serde_json::from_str(key).map_err(fail)?;
        match kind.as_str() {
            "DateTimeFormat" => date_time(&locale, &o),
            "NumberFormat" => number(&locale, &o).map(|n| Formatter::Number(Box::new(n))),
            "PluralRules" => {
                let l = locale_with(&locale, &[])?;
                let rules = if s(&o, "type") == Some("ordinal") {
                    PluralRules::try_new_ordinal((&l).into())
                } else {
                    PluralRules::try_new_cardinal((&l).into())
                };
                rules.map(Formatter::Plural).map_err(fail)
            }
            "Collator" => collator(&locale, &o),
            "RelativeTimeFormat" => relative(&locale, &o),
            "ListFormat" => list(&locale, &o),
            other => Err(format!("unknown formatter {other}")),
        }
    }

    /// Format `a` (and `b`), as text or as parts' JSON.
    ///
    /// - DateTimeFormat: `a` is the time in epoch milliseconds.
    /// - NumberFormat: `a` is the number, already rounded, as a decimal string.
    /// - PluralRules: `a` likewise; gives the category.
    /// - RelativeTimeFormat: `a` is the (rounded) value; the unit is in the key.
    /// - ListFormat: `a` is the items' JSON array.
    pub fn format(&self, a: &str, _b: &str, as_parts: bool) -> Result<String, Fail> {
        let out = |w: &dyn Fn(bool) -> Result<String, Fail>| w(as_parts);
        match self {
            Formatter::DateTime { fmt, zone, id } => {
                let ms: f64 = a.parse().map_err(fail)?;
                if !ms.is_finite() || ms.abs() > 8.64e15 {
                    return Err("Invalid time value".into());
                }
                let ms = ms as i64;
                let ts = jiff::Timestamp::from_millisecond(ms).map_err(fail)?;
                let offset = zone.to_offset(ts).seconds();
                let offset = UtcOffset::try_from_seconds(offset).map_err(fail)?;
                let local =
                    ZonedDateTime::<Iso, UtcOffset>::from_epoch_milliseconds_and_utc_offset(ms, offset);
                let zdt = ZonedDateTime {
                    date: local.date,
                    time: local.time,
                    zone: id
                        .with_offset(Some(offset))
                        .with_zone_name_timestamp(ZoneNameTimestamp::from_epoch_seconds(ms.div_euclid(1000))),
                };
                let f = fmt.format(&zdt);
                out(&|p| Ok(if p { to_json(&parts(&f, date_part)) } else { f.to_string() }))
            }
            Formatter::Number(n) => {
                let d = decimal(a)?;
                Ok(match &**n {
                    Number::Decimal(f, sign) => {
                        let d = signed(d, *sign);
                        let w = f.format(&d);
                        if as_parts { to_json(&parts(&w, number_part)) } else { w.to_string() }
                    }
                    Number::Percent(f, sign) => {
                        let d = signed(d, *sign);
                        let w = f.format(&d);
                        if as_parts { to_json(&parts(&w, number_part)) } else { w.to_string() }
                    }
                    Number::Currency(f, sign) => {
                        let d = signed(d, *sign);
                        let w = f.format_fixed_decimal(&d);
                        if as_parts {
                            to_json(&parts(&w, number_part))
                        } else {
                            w.write_to_string().into_owned()
                        }
                    }
                })
            }
            Formatter::Plural(rules) => Ok(category(rules.category_for(&decimal(a)?)).into()),
            Formatter::Relative { fmt, unit } => {
                let w = fmt.format(decimal(a)?);
                if as_parts {
                    let mut list = parts(&w, number_part);
                    // ECMA-402 tags a relative time's number parts with their unit.
                    let json: Vec<Value> = list
                        .drain(..)
                        .map(|(t, v)| {
                            if t == "literal" {
                                serde_json::json!({"type": t, "value": v})
                            } else {
                                serde_json::json!({"type": t, "value": v, "unit": unit})
                            }
                        })
                        .collect();
                    Ok(Value::Array(json).to_string())
                } else {
                    Ok(w.to_string())
                }
            }
            Formatter::List(f) => {
                let items: Vec<String> = serde_json::from_str(a).map_err(fail)?;
                let w = f.format(items.iter().map(String::as_str));
                Ok(if as_parts { to_json(&parts(&w, list_part)) } else { w.write_to_string().into_owned() })
            }
            Formatter::Collator(_) => Err("a Collator compares, it doesn't format".into()),
        }
    }

    /// A Collator's comparison: -1, 0 or 1.
    pub fn compare(&self, a: &str, b: &str) -> Result<i32, Fail> {
        match self {
            Formatter::Collator(c) => Ok(c.compare(a, b) as i32),
            _ => Err("not a Collator".into()),
        }
    }

    /// A PluralRules' categories, as JSON.
    pub fn categories(&self) -> Result<String, Fail> {
        match self {
            Formatter::Plural(rules) => {
                let names: Vec<&str> = rules.categories().map(category).collect();
                Ok(serde_json::to_string(&names).map_err(fail)?)
            }
            _ => Err("not a PluralRules".into()),
        }
    }
}

fn decimal(a: &str) -> Result<Decimal, Fail> {
    Decimal::try_from_str(a).map_err(|e| format!("{a}: {e}"))
}

fn signed(mut d: Decimal, sign: Option<SignDisplay>) -> Decimal {
    if let Some(s) = sign {
        d.apply_sign_display(s);
    }
    d
}

fn category(c: PluralCategory) -> &'static str {
    match c {
        PluralCategory::Zero => "zero",
        PluralCategory::One => "one",
        PluralCategory::Two => "two",
        PluralCategory::Few => "few",
        PluralCategory::Many => "many",
        PluralCategory::Other => "other",
    }
}

fn date_part(p: &Part) -> Option<&'static str> {
    use icu_datetime::parts as dp;
    Some(match *p {
        dp::ERA => "era",
        dp::YEAR => "year",
        dp::RELATED_YEAR => "relatedYear",
        dp::YEAR_NAME => "yearName",
        dp::MONTH => "month",
        dp::DAY => "day",
        dp::WEEKDAY => "weekday",
        dp::DAY_PERIOD => "dayPeriod",
        dp::HOUR => "hour",
        dp::MINUTE => "minute",
        dp::SECOND => "second",
        dp::TIME_ZONE_NAME => "timeZoneName",
        _ => return None,
    })
}

fn number_part(p: &Part) -> Option<&'static str> {
    use icu_decimal::parts as np;
    Some(match *p {
        np::INTEGER => "integer",
        np::FRACTION => "fraction",
        np::DECIMAL => "decimal",
        np::GROUP => "group",
        np::MINUS_SIGN => "minusSign",
        np::PLUS_SIGN => "plusSign",
        _ => return None,
    })
}

fn list_part(p: &Part) -> Option<&'static str> {
    (*p == icu_list::parts::ELEMENT).then_some("element")
}

fn date_time(locale: &str, o: &Value) -> Result<Formatter, Fail> {
    let zone_name = s(o, "timeZone").unwrap_or("UTC");
    let zone = jiff::tz::TimeZone::get(zone_name).map_err(|e| format!("timeZone {zone_name}: {e}"))?;
    let id = TimeZone::from_iana_id(zone_name);
    let l = locale_with(locale, &[("hc", s(o, "hourCycle"))])?;
    let field_set = if s(o, "dateStyle").is_some() || s(o, "timeStyle").is_some() {
        styles(s(o, "dateStyle"), s(o, "timeStyle"))?
    } else {
        field_bag(o).to_composite_field_set()
    };
    let fmt = DateTimeFormatter::try_new((&l).into(), field_set).map_err(fail)?;
    Ok(Formatter::DateTime { fmt: Box::new(fmt), zone, id })
}

/// `dateStyle` / `timeStyle` as a field set. ICU4X has one length for both, so
/// the date's wins; `full` is a long date with its weekday.
fn styles(date: Option<&str>, time: Option<&str>) -> Result<CompositeFieldSet, Fail> {
    let length = |s: &str| match s {
        "full" | "long" => Length::Long,
        "medium" => Length::Medium,
        _ => Length::Short,
    };
    let mut b = FieldSetBuilder::new();
    b.length = date.or(time).map(length);
    b.date_fields = date.map(|d| if d == "full" { DateFields::YMDE } else { DateFields::YMD });
    if let Some(t) = time {
        b.time_precision = Some(if t == "short" { TimePrecision::Minute } else { TimePrecision::Second });
        b.zone_style = match t {
            "full" => Some(ZoneStyle::SpecificLong),
            "long" => Some(ZoneStyle::SpecificShort),
            _ => None,
        };
    }
    b.build_composite().map_err(|e| format!("{e:?}"))
}

/// The component options (`year: "numeric"`...) as ICU4X's ECMA-402 field bag.
fn field_bag(o: &Value) -> DateTimeFieldBag {
    let mut bag = DateTimeFieldBag::default();
    bag.era = s(o, "era").map(|v| match v {
        "long" => field::Era::Long,
        "narrow" => field::Era::Narrow,
        _ => field::Era::Short,
    });
    bag.year =
        s(o, "year").map(|v| if v == "2-digit" { field::Year::TwoDigit } else { field::Year::Numeric });
    bag.month = s(o, "month").map(|v| match v {
        "2-digit" => field::Month::TwoDigit,
        "long" => field::Month::Long,
        "short" => field::Month::Short,
        "narrow" => field::Month::Narrow,
        _ => field::Month::Numeric,
    });
    bag.day = s(o, "day").map(|v| if v == "2-digit" { field::Day::TwoDigit } else { field::Day::Numeric });
    bag.weekday = s(o, "weekday").map(|v| match v {
        "long" => field::Weekday::Long,
        "narrow" => field::Weekday::Narrow,
        _ => field::Weekday::Short,
    });
    bag.hour =
        s(o, "hour").map(|v| if v == "2-digit" { field::Hour::TwoDigit } else { field::Hour::Numeric });
    bag.minute =
        s(o, "minute").map(|v| if v == "2-digit" { field::Minute::TwoDigit } else { field::Minute::Numeric });
    bag.second =
        s(o, "second").map(|v| if v == "2-digit" { field::Second::TwoDigit } else { field::Second::Numeric });
    bag.fractional_second_digits = o.get("fractionalSecondDigits").and_then(Value::as_u64).map(|n| match n {
        1 => field::FractionalSecondDigits::F1,
        2 => field::FractionalSecondDigits::F2,
        _ => field::FractionalSecondDigits::F3,
    });
    bag.time_zone_name = s(o, "timeZoneName").map(|v| match v {
        "long" => field::TimeZoneName::LongSpecific,
        "shortOffset" => field::TimeZoneName::ShortOffset,
        "longOffset" => field::TimeZoneName::LongOffset,
        "shortGeneric" => field::TimeZoneName::ShortGeneric,
        "longGeneric" => field::TimeZoneName::LongGeneric,
        _ => field::TimeZoneName::ShortSpecific,
    });
    bag.hour_kind = match s(o, "hourCycle") {
        Some("h11" | "h12") => Some(field::HourKind::Clock12),
        Some("h23" | "h24") => Some(field::HourKind::Clock24),
        _ => None,
    };
    bag
}

fn number(locale: &str, o: &Value) -> Result<Number, Fail> {
    let l = locale_with(locale, &[("nu", s(o, "numberingSystem"))])?;
    let grouping = match s(o, "useGrouping") {
        Some("always") => GroupingStrategy::Always,
        Some("min2") => GroupingStrategy::Min2,
        Some("false") => GroupingStrategy::Never,
        _ => GroupingStrategy::Auto,
    };
    let sign = match s(o, "signDisplay") {
        Some("always") => Some(SignDisplay::Always),
        Some("exceptZero") => Some(SignDisplay::ExceptZero),
        Some("never") => Some(SignDisplay::Never),
        Some("negative") => Some(SignDisplay::Negative),
        _ => None,
    };
    let mut options = DecimalFormatterOptions::default();
    options.grouping_strategy = Some(grouping);
    let decimal = DecimalFormatter::try_new((&l).into(), options).map_err(fail)?;
    Ok(match s(o, "style") {
        Some("percent") => Number::Percent(
            PercentFormatter::try_new_with_decimal_formatter((&l).into(), decimal, Default::default())
                .map_err(fail)?,
            sign,
        ),
        Some("currency") => {
            let code = s(o, "currency").unwrap_or("USD");
            let code: CurrencyType =
                code.to_ascii_lowercase().parse().map_err(|_| format!("currency {code}"))?;
            let options = CurrencyFormatterOptions::default();
            let f = match s(o, "currencyDisplay") {
                Some("code") => CurrencyFormatter::try_new_code((&l).into(), code, options),
                Some("narrowSymbol") => CurrencyFormatter::try_new_symbol_narrow((&l).into(), code, options),
                _ => CurrencyFormatter::try_new_symbol((&l).into(), code, options),
            }
            .map_err(fail)?;
            Number::Currency(f, sign)
        }
        _ => Number::Decimal(decimal, sign),
    })
}

fn collator(locale: &str, o: &Value) -> Result<Formatter, Fail> {
    let numeric = o.get("numeric").and_then(Value::as_bool).map(|n| if n { "true" } else { "false" });
    let case_first = s(o, "caseFirst");
    let l = locale_with(locale, &[("kf", case_first), ("kn", numeric)])?;
    let mut options = CollatorOptions::default();
    match s(o, "sensitivity") {
        Some("base") => options.strength = Some(Strength::Primary),
        Some("accent") => options.strength = Some(Strength::Secondary),
        Some("case") => {
            options.strength = Some(Strength::Primary);
            options.case_level = Some(CaseLevel::On);
        }
        _ => options.strength = Some(Strength::Tertiary),
    }
    if o.get("ignorePunctuation").and_then(Value::as_bool) == Some(true) {
        options.alternate_handling = Some(AlternateHandling::Shifted);
    }
    Collator::try_new((&l).into(), options).map(Formatter::Collator).map_err(fail)
}

fn relative(locale: &str, o: &Value) -> Result<Formatter, Fail> {
    let l = locale_with(locale, &[])?;
    let mut options = RelativeTimeFormatterOptions::default();
    if s(o, "numeric") == Some("auto") {
        options = options.with_numeric(Numeric::Auto);
    }
    let unit = s(o, "unit").unwrap_or("second").to_owned();
    let p = (&l).into();
    use RelativeTimeFormatter as R;
    let fmt = match (s(o, "style").unwrap_or("long"), unit.as_str()) {
        ("long", "second") => R::try_new_long_second(p, options),
        ("long", "minute") => R::try_new_long_minute(p, options),
        ("long", "hour") => R::try_new_long_hour(p, options),
        ("long", "day") => R::try_new_long_day(p, options),
        ("long", "week") => R::try_new_long_week(p, options),
        ("long", "month") => R::try_new_long_month(p, options),
        ("long", "quarter") => R::try_new_long_quarter(p, options),
        ("long", "year") => R::try_new_long_year(p, options),
        ("short", "second") => R::try_new_short_second(p, options),
        ("short", "minute") => R::try_new_short_minute(p, options),
        ("short", "hour") => R::try_new_short_hour(p, options),
        ("short", "day") => R::try_new_short_day(p, options),
        ("short", "week") => R::try_new_short_week(p, options),
        ("short", "month") => R::try_new_short_month(p, options),
        ("short", "quarter") => R::try_new_short_quarter(p, options),
        ("short", "year") => R::try_new_short_year(p, options),
        (_, "second") => R::try_new_narrow_second(p, options),
        (_, "minute") => R::try_new_narrow_minute(p, options),
        (_, "hour") => R::try_new_narrow_hour(p, options),
        (_, "day") => R::try_new_narrow_day(p, options),
        (_, "week") => R::try_new_narrow_week(p, options),
        (_, "month") => R::try_new_narrow_month(p, options),
        (_, "quarter") => R::try_new_narrow_quarter(p, options),
        (_, "year") => R::try_new_narrow_year(p, options),
        (_, other) => return Err(format!("Invalid unit argument {other}")),
    }
    .map_err(fail)?;
    Ok(Formatter::Relative { fmt: Box::new(fmt), unit })
}

fn list(locale: &str, o: &Value) -> Result<Formatter, Fail> {
    let l = locale_with(locale, &[])?;
    let length = match s(o, "style") {
        Some("short") => ListLength::Short,
        Some("narrow") => ListLength::Narrow,
        _ => ListLength::Wide,
    };
    let options = ListFormatterOptions::default().with_length(length);
    let f = match s(o, "type") {
        Some("disjunction") => ListFormatter::try_new_or((&l).into(), options),
        Some("unit") => ListFormatter::try_new_unit((&l).into(), options),
        _ => ListFormatter::try_new_and((&l).into(), options),
    };
    f.map(Formatter::List).map_err(fail)
}
