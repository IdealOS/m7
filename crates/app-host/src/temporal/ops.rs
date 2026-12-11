//! The operations `temporal.js` calls: `Kind.method` with a JSON array of
//! arguments, answering JSON. See the module docs in `mod.rs` for the shapes.
//!
//! A value from JS (`Item`) is one of:
//! - `{"k": kind, "s": string}`: a Temporal object, as `temporal.js` keeps it;
//! - `{"str": string}`: a string to parse;
//! - `{"bag": {...}}`: a property bag, its fields already numbers or strings
//!   (with `calendar`, `timeZone` and `offset` among them, as given).

use std::str::FromStr;

use serde_json::{Map, Value, json};
use temporal_rs::fields::{CalendarFields, DateTimeFields, YearMonthCalendarFields, ZonedDateTimeFields};
use temporal_rs::options::{
    DifferenceSettings, Disambiguation, DisplayCalendar, DisplayOffset, DisplayTimeZone,
    OffsetDisambiguation, Overflow, RelativeTo, RoundingIncrement, RoundingMode, RoundingOptions,
    ToStringRoundingOptions, Unit,
};
use temporal_rs::parsers::Precision;
use temporal_rs::partial::{
    PartialDate, PartialDateTime, PartialDuration, PartialTime, PartialYearMonth, PartialZonedDateTime,
};
use temporal_rs::provider::TransitionDirection;

/// Time zones, from the tzdb Intl uses (see zones.rs).
static P: &super::zones::Zones = &super::zones::ZONES;
use temporal_rs::{
    Calendar, Duration, Instant, MonthCode, PlainDate, PlainDateTime, PlainMonthDay, PlainTime,
    PlainYearMonth, TemporalError, TimeZone, UtcOffset, ZonedDateTime,
};

/// Why an operation failed, as the JS error it becomes.
#[derive(Debug)]
pub enum Error {
    Type(String),
    Range(String),
}

impl From<TemporalError> for Error {
    fn from(e: TemporalError) -> Error {
        let message = e.to_string();
        match e.kind() {
            temporal_rs::error::ErrorKind::Type => Error::Type(message),
            _ => Error::Range(message),
        }
    }
}

type R<T> = Result<T, Error>;

thread_local! {
    /// Whether results carry their fields (`f`). Only the `fields` op asks:
    /// temporal.js fetches them the first time a getter needs them, so
    /// arithmetic doesn't pay for working out the week of the year.
    static FIELDS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn want() -> bool {
    FIELDS.with(|f| f.get())
}

/// The fields of a Temporal object (`{k, s}`), as its getters give them.
fn fields(v: &Value) -> R<Value> {
    let (Some(k), Some(s)) = (v.get("k").and_then(Value::as_str), v.get("s")) else {
        return type_err("not a Temporal object");
    };
    FIELDS.with(|f| f.set(true));
    let r = match k {
        "PlainDate" => Ok(plain_date(&date_of(s)?)),
        "PlainTime" => plain_time(&time_of(s)?),
        "PlainDateTime" => plain_date_time(&date_time_of(s)?),
        "ZonedDateTime" => zdt(&zdt_of(s)?),
        "Instant" => Ok(instant(&instant_of(s)?)),
        "Duration" => Ok(duration(&duration_of(s)?)),
        "PlainYearMonth" => Ok(year_month(&year_month_of(s)?)),
        "PlainMonthDay" => Ok(month_day(&month_day_of(s)?)),
        _ => type_err("not a Temporal object"),
    };
    FIELDS.with(|f| f.set(false));
    Ok(r?["f"].clone())
}

fn type_err<T>(m: impl Into<String>) -> R<T> {
    Err(Error::Type(m.into()))
}

fn range_err<T>(m: impl Into<String>) -> R<T> {
    Err(Error::Range(m.into()))
}

/// Run `op` on `args` (a JSON array).
pub fn call(op: &str, args: &str) -> R<Value> {
    let args: Vec<Value> =
        serde_json::from_str(args).map_err(|e| Error::Type(format!("bad arguments: {e}")))?;
    let a = |i: usize| args.get(i).unwrap_or(&Value::Null);
    let o = |i: usize| a(i).as_object().cloned().unwrap_or_default();
    Ok(match op {
        "fields" => fields(a(0))?,
        // Now.
        "Now.instant" => instant(&Instant::try_new(now_ns())?),
        "Now.timeZoneId" => json!(default_zone()),
        "Now.zonedDateTimeISO" => {
            zdt(&ZonedDateTime::try_new_iso_with_provider(now_ns(), zone_or_default(a(0))?, P)?)?
        }
        "Now.plainDateTimeISO" => plain_date_time(
            &ZonedDateTime::try_new_iso_with_provider(now_ns(), zone_or_default(a(0))?, P)?
                .to_plain_date_time(),
        )?,
        "Now.plainDateISO" => plain_date(
            &ZonedDateTime::try_new_iso_with_provider(now_ns(), zone_or_default(a(0))?, P)?.to_plain_date(),
        ),
        "Now.plainTimeISO" => plain_time(
            &ZonedDateTime::try_new_iso_with_provider(now_ns(), zone_or_default(a(0))?, P)?.to_plain_time(),
        )?,

        // PlainDate.
        "PlainDate.new" => {
            plain_date(&PlainDate::try_new(int(a(0))?, int(a(1))?, int(a(2))?, calendar(a(3))?)?)
        }
        "PlainDate.from" => plain_date(&to_date(a(0), &o(1))?),
        "PlainDate.compare" => {
            json!(to_date(a(0), &Map::new())?.compare_iso(&to_date(a(1), &Map::new())?) as i8)
        }
        "PlainDate.add" | "PlainDate.subtract" => {
            let (d, dur) = (date_of(a(0))?, to_duration(a(1))?);
            let r = if op.ends_with("add") {
                d.add(&dur, overflow(&o(2))?)?
            } else {
                d.subtract(&dur, overflow(&o(2))?)?
            };
            plain_date(&r)
        }
        "PlainDate.until" | "PlainDate.since" => {
            let (d, other) = (date_of(a(0))?, to_date(a(1), &Map::new())?);
            let s = difference(&o(2))?;
            duration(&if op.ends_with("until") { d.until(&other, s)? } else { d.since(&other, s)? })
        }
        "PlainDate.with" => {
            plain_date(&date_of(a(0))?.with(calendar_fields(&bag(a(1))?)?, overflow(&o(2))?)?)
        }
        "PlainDate.withCalendar" => plain_date(&date_of(a(0))?.with_calendar(calendar(a(1))?)),
        "PlainDate.toString" => json!(date_of(a(0))?.to_ixdtf_string(display_calendar(&o(1))?)),
        "PlainDate.toPlainDateTime" => {
            let time = if a(1).is_null() { None } else { Some(to_time(a(1), &Map::new())?) };
            plain_date_time(&date_of(a(0))?.to_plain_date_time(time)?)?
        }
        "PlainDate.toZonedDateTime" => {
            let time = if a(2).is_null() { None } else { Some(to_time(a(2), &Map::new())?) };
            zdt(&date_of(a(0))?.to_zoned_date_time_with_provider(zone(a(1))?, time, P)?)?
        }
        "PlainDate.toPlainYearMonth" => year_month(&date_of(a(0))?.to_plain_year_month()?),
        "PlainDate.toPlainMonthDay" => month_day(&date_of(a(0))?.to_plain_month_day()?),

        // PlainTime.
        "PlainTime.new" => plain_time(&PlainTime::try_new(
            int(a(0))?,
            int(a(1))?,
            int(a(2))?,
            int(a(3))?,
            int(a(4))?,
            int(a(5))?,
        )?)?,
        "PlainTime.from" => plain_time(&to_time(a(0), &o(1))?)?,
        "PlainTime.compare" => {
            let (x, y) = (to_time(a(0), &Map::new())?, to_time(a(1), &Map::new())?);
            json!(x.cmp(&y) as i8)
        }
        "PlainTime.add" => plain_time(&time_of(a(0))?.add(&to_duration(a(1))?)?)?,
        "PlainTime.subtract" => plain_time(&time_of(a(0))?.subtract(&to_duration(a(1))?)?)?,
        "PlainTime.until" | "PlainTime.since" => {
            let (t, other) = (time_of(a(0))?, to_time(a(1), &Map::new())?);
            let s = difference(&o(2))?;
            duration(&if op.ends_with("until") { t.until(&other, s)? } else { t.since(&other, s)? })
        }
        "PlainTime.round" => plain_time(&time_of(a(0))?.round(rounding(&o(1))?)?)?,
        "PlainTime.with" => plain_time(&time_of(a(0))?.with(partial_time(&bag(a(1))?)?, overflow(&o(2))?)?)?,
        "PlainTime.toString" => json!(time_of(a(0))?.to_ixdtf_string(to_string_options(&o(1))?)?),

        // PlainDateTime.
        "PlainDateTime.new" => plain_date_time(&PlainDateTime::try_new(
            int(a(0))?,
            int(a(1))?,
            int(a(2))?,
            int(a(3))?,
            int(a(4))?,
            int(a(5))?,
            int(a(6))?,
            int(a(7))?,
            int(a(8))?,
            calendar(a(9))?,
        )?)?,
        "PlainDateTime.from" => plain_date_time(&to_date_time(a(0), &o(1))?)?,
        "PlainDateTime.compare" => {
            json!(to_date_time(a(0), &Map::new())?.compare_iso(&to_date_time(a(1), &Map::new())?) as i8)
        }
        "PlainDateTime.add" | "PlainDateTime.subtract" => {
            let (d, dur) = (date_time_of(a(0))?, to_duration(a(1))?);
            let r = if op.ends_with("add") {
                d.add(&dur, overflow(&o(2))?)?
            } else {
                d.subtract(&dur, overflow(&o(2))?)?
            };
            plain_date_time(&r)?
        }
        "PlainDateTime.until" | "PlainDateTime.since" => {
            let (d, other) = (date_time_of(a(0))?, to_date_time(a(1), &Map::new())?);
            let s = difference(&o(2))?;
            duration(&if op.ends_with("until") { d.until(&other, s)? } else { d.since(&other, s)? })
        }
        "PlainDateTime.round" => plain_date_time(&date_time_of(a(0))?.round(rounding(&o(1))?)?)?,
        "PlainDateTime.with" => {
            let b = bag(a(1))?;
            let fields = DateTimeFields { calendar_fields: calendar_fields(&b)?, time: partial_time(&b)? };
            plain_date_time(&date_time_of(a(0))?.with(fields, overflow(&o(2))?)?)?
        }
        "PlainDateTime.withPlainTime" => {
            let time = if a(1).is_null() { None } else { Some(to_time(a(1), &Map::new())?) };
            plain_date_time(&date_time_of(a(0))?.with_time(time)?)?
        }
        "PlainDateTime.withCalendar" => plain_date_time(&date_time_of(a(0))?.with_calendar(calendar(a(1))?))?,
        "PlainDateTime.toString" => {
            json!(date_time_of(a(0))?.to_ixdtf_string(to_string_options(&o(1))?, display_calendar(&o(1))?)?)
        }
        "PlainDateTime.toZonedDateTime" => zdt(&date_time_of(a(0))?.to_zoned_date_time_with_provider(
            zone(a(1))?,
            disambiguation(&o(2))?.unwrap_or(Disambiguation::Compatible),
            P,
        )?)?,
        "PlainDateTime.toPlainDate" => plain_date(&date_time_of(a(0))?.to_plain_date()),
        "PlainDateTime.toPlainTime" => plain_time(&date_time_of(a(0))?.to_plain_time())?,

        // ZonedDateTime.
        "ZonedDateTime.new" => {
            zdt(&ZonedDateTime::try_new_with_provider(nanos(a(0))?, zone(a(1))?, calendar(a(2))?, P)?)?
        }
        "ZonedDateTime.from" => zdt(&to_zdt(a(0), &o(1))?)?,
        "ZonedDateTime.compare" => {
            let (x, y) = (to_zdt(a(0), &Map::new())?, to_zdt(a(1), &Map::new())?);
            json!(x.compare_instant(&y) as i8)
        }
        "ZonedDateTime.add" | "ZonedDateTime.subtract" => {
            let (z, dur) = (zdt_of(a(0))?, to_duration(a(1))?);
            let r = if op.ends_with("add") {
                z.add_with_provider(&dur, overflow(&o(2))?, P)?
            } else {
                z.subtract_with_provider(&dur, overflow(&o(2))?, P)?
            };
            zdt(&r)?
        }
        "ZonedDateTime.until" | "ZonedDateTime.since" => {
            let (z, other) = (zdt_of(a(0))?, to_zdt(a(1), &Map::new())?);
            let s = difference(&o(2))?;
            duration(&if op.ends_with("until") {
                z.until_with_provider(&other, s, P)?
            } else {
                z.since_with_provider(&other, s, P)?
            })
        }
        "ZonedDateTime.round" => zdt(&zdt_of(a(0))?.round_with_provider(rounding(&o(1))?, P)?)?,
        "ZonedDateTime.with" => {
            let b = bag(a(1))?;
            let fields = ZonedDateTimeFields {
                calendar_fields: calendar_fields(&b)?,
                time: partial_time(&b)?,
                offset: offset_field(&b)?,
            };
            let opts = o(2);
            zdt(&zdt_of(a(0))?.with_with_provider(
                fields,
                disambiguation(&opts)?,
                offset_option(&opts)?,
                overflow(&opts)?,
                P,
            )?)?
        }
        "ZonedDateTime.withPlainTime" => {
            let time = if a(1).is_null() { None } else { Some(to_time(a(1), &Map::new())?) };
            zdt(&zdt_of(a(0))?.with_plain_time_and_provider(time, P)?)?
        }
        "ZonedDateTime.withTimeZone" => zdt(&zdt_of(a(0))?.with_time_zone_with_provider(zone(a(1))?, P)?)?,
        "ZonedDateTime.withCalendar" => zdt(&zdt_of(a(0))?.with_calendar(calendar(a(1))?))?,
        "ZonedDateTime.startOfDay" => zdt(&zdt_of(a(0))?.start_of_day_with_provider(P)?)?,
        "ZonedDateTime.hoursInDay" => json!(zdt_of(a(0))?.hours_in_day_with_provider(P)?),
        "ZonedDateTime.getTimeZoneTransition" => {
            let direction = match a(1).as_str() {
                Some("next") => TransitionDirection::Next,
                Some("previous") => TransitionDirection::Previous,
                _ => return range_err("direction is \"next\" or \"previous\""),
            };
            match zdt_of(a(0))?.get_time_zone_transition_with_provider(direction, P)? {
                Some(z) => zdt(&z)?,
                None => Value::Null,
            }
        }
        "ZonedDateTime.toString" => {
            let opts = o(1);
            json!(zdt_of(a(0))?.to_ixdtf_string_with_provider(
                display_offset(&opts)?,
                display_time_zone(&opts)?,
                display_calendar(&opts)?,
                to_string_options(&opts)?,
                P,
            )?)
        }
        "ZonedDateTime.toInstant" => instant(&zdt_of(a(0))?.to_instant()),
        "ZonedDateTime.toPlainDate" => plain_date(&zdt_of(a(0))?.to_plain_date()),
        "ZonedDateTime.toPlainTime" => plain_time(&zdt_of(a(0))?.to_plain_time())?,
        "ZonedDateTime.toPlainDateTime" => plain_date_time(&zdt_of(a(0))?.to_plain_date_time())?,

        // Instant.
        "Instant.new" => instant(&Instant::try_new(nanos(a(0))?)?),
        "Instant.fromEpochMilliseconds" => {
            let ms =
                a(0).as_f64().filter(|v| v.fract() == 0.0).ok_or(Error::Range("not an integer".into()))?;
            instant(&Instant::from_epoch_milliseconds(ms as i64)?)
        }
        "Instant.from" => instant(&to_instant(a(0))?),
        "Instant.add" => instant(&instant_of(a(0))?.add(&to_duration(a(1))?)?),
        "Instant.subtract" => instant(&instant_of(a(0))?.subtract(&to_duration(a(1))?)?),
        "Instant.until" | "Instant.since" => {
            let (i, other) = (instant_of(a(0))?, to_instant(a(1))?);
            let s = difference(&o(2))?;
            duration(&if op.ends_with("until") { i.until(&other, s)? } else { i.since(&other, s)? })
        }
        "Instant.round" => instant(&instant_of(a(0))?.round(rounding(&o(1))?)?),
        "Instant.toString" => {
            let opts = o(1);
            let tz = match opts.get("timeZone") {
                None | Some(Value::Null) => None,
                Some(v) => Some(zone(v)?),
            };
            json!(instant_of(a(0))?.to_ixdtf_string_with_provider(tz, to_string_options(&opts)?, P)?)
        }
        "Instant.toZonedDateTimeISO" => {
            zdt(&instant_of(a(0))?.to_zoned_date_time_iso_with_provider(zone(a(1))?, P)?)?
        }

        // Duration.
        "Duration.new" => {
            let n = |i| -> R<i64> { int(a(i)) };
            duration(&Duration::new(
                n(0)?,
                n(1)?,
                n(2)?,
                n(3)?,
                n(4)?,
                n(5)?,
                n(6)?,
                n(7)?,
                int(a(8))?,
                int(a(9))?,
            )?)
        }
        "Duration.from" => duration(&to_duration(a(0))?),
        "Duration.with" => {
            let d = duration_of(a(0))?;
            let p = partial_duration(&bag(a(1))?)?;
            duration(&Duration::new(
                p.years.unwrap_or(d.years()),
                p.months.unwrap_or(d.months()),
                p.weeks.unwrap_or(d.weeks()),
                p.days.unwrap_or(d.days()),
                p.hours.unwrap_or(d.hours()),
                p.minutes.unwrap_or(d.minutes()),
                p.seconds.unwrap_or(d.seconds()),
                p.milliseconds.unwrap_or(d.milliseconds()),
                p.microseconds.unwrap_or(d.microseconds()),
                p.nanoseconds.unwrap_or(d.nanoseconds()),
            )?)
        }
        "Duration.negated" => duration(&duration_of(a(0))?.negated()),
        "Duration.abs" => duration(&duration_of(a(0))?.abs()),
        "Duration.add" => duration(&duration_of(a(0))?.add(&to_duration(a(1))?)?),
        "Duration.subtract" => duration(&duration_of(a(0))?.subtract(&to_duration(a(1))?)?),
        "Duration.round" => {
            let opts = o(1);
            duration(&duration_of(a(0))?.round_with_provider(rounding(&opts)?, relative_to(&opts)?, P)?)
        }
        "Duration.total" => {
            let opts = o(1);
            let unit = unit(opts.get("unit"))?.ok_or(Error::Range("unit is required".into()))?;
            json!(duration_of(a(0))?.total_with_provider(unit, relative_to(&opts)?, P)?.as_inner())
        }
        "Duration.compare" => {
            let (x, y) = (to_duration(a(0))?, to_duration(a(1))?);
            json!(x.compare_with_provider(&y, relative_to(&o(2))?, P)? as i8)
        }
        "Duration.toString" => json!(duration_of(a(0))?.as_temporal_string(to_string_options(&o(1))?)?),

        // PlainYearMonth.
        "PlainYearMonth.new" => {
            let day = if a(3).is_null() { None } else { Some(int(a(3))?) };
            year_month(&PlainYearMonth::try_new(int(a(0))?, int(a(1))?, day, calendar(a(2))?)?)
        }
        "PlainYearMonth.from" => year_month(&to_year_month(a(0), &o(1))?),
        "PlainYearMonth.compare" => {
            json!(to_year_month(a(0), &Map::new())?.compare_iso(&to_year_month(a(1), &Map::new())?) as i8)
        }
        "PlainYearMonth.add" | "PlainYearMonth.subtract" => {
            let (ym, dur) = (year_month_of(a(0))?, to_duration(a(1))?);
            let ov = overflow(&o(2))?.unwrap_or(Overflow::Constrain);
            year_month(&if op.ends_with("add") { ym.add(&dur, ov)? } else { ym.subtract(&dur, ov)? })
        }
        "PlainYearMonth.until" | "PlainYearMonth.since" => {
            let (ym, other) = (year_month_of(a(0))?, to_year_month(a(1), &Map::new())?);
            let s = difference(&o(2))?;
            duration(&if op.ends_with("until") { ym.until(&other, s)? } else { ym.since(&other, s)? })
        }
        "PlainYearMonth.with" => {
            year_month(&year_month_of(a(0))?.with(year_month_fields(&bag(a(1))?)?, overflow(&o(2))?)?)
        }
        "PlainYearMonth.toString" => json!(year_month_of(a(0))?.to_ixdtf_string(display_calendar(&o(1))?)),
        "PlainYearMonth.toPlainDate" => {
            let b = bag(a(1))?;
            let fields = CalendarFields { day: field(&b, "day")?, ..Default::default() };
            plain_date(&year_month_of(a(0))?.to_plain_date(Some(fields))?)
        }

        // PlainMonthDay.
        "PlainMonthDay.new" => {
            let year = if a(3).is_null() { None } else { Some(int(a(3))?) };
            month_day(&PlainMonthDay::new_with_overflow(
                int(a(0))?,
                int(a(1))?,
                calendar(a(2))?,
                Overflow::Reject,
                year,
            )?)
        }
        "PlainMonthDay.from" => month_day(&to_month_day(a(0), &o(1))?),
        "PlainMonthDay.with" => {
            month_day(&month_day_of(a(0))?.with(calendar_fields(&bag(a(1))?)?, overflow(&o(2))?)?)
        }
        "PlainMonthDay.toString" => json!(month_day_of(a(0))?.to_ixdtf_string(display_calendar(&o(1))?)),
        "PlainMonthDay.toPlainDate" => {
            let b = bag(a(1))?;
            let fields = CalendarFields { year: field(&b, "year")?, ..Default::default() };
            plain_date(&month_day_of(a(0))?.to_plain_date(Some(fields))?)
        }

        _ => return type_err(format!("Temporal has no operation {op}")),
    })
}

// ---- The clock and the default zone.

fn now_ns() -> i128 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    since.as_nanos() as i128
}

/// The zone apps run in, as Intl has it.
fn default_zone() -> String {
    crate::intl::defaults().1
}

fn zone_or_default(v: &Value) -> R<TimeZone> {
    if v.is_null() { Ok(TimeZone::try_from_str_with_provider(&default_zone(), P)?) } else { zone(v) }
}

// ---- Arguments.

fn int<T: TryFrom<i128>>(v: &Value) -> R<T> {
    let n = v.as_f64().ok_or(Error::Type("expected a number".into()))?;
    if !n.is_finite() || n.fract() != 0.0 {
        return range_err(format!("{n} is not an integer"));
    }
    T::try_from(n as i128).map_err(|_| Error::Range(format!("{n} is out of range")))
}

/// Epoch nanoseconds, as a decimal string (from a BigInt).
fn nanos(v: &Value) -> R<i128> {
    v.as_str().and_then(|s| s.parse().ok()).ok_or(Error::Type("expected epoch nanoseconds".into()))
}

fn calendar(v: &Value) -> R<Calendar> {
    match v {
        Value::Null => Ok(Calendar::default()),
        Value::String(s) => Ok(Calendar::from_str(s)?),
        _ => type_err("a calendar is a string"),
    }
}

fn zone(v: &Value) -> R<TimeZone> {
    match v.as_str() {
        Some(s) => Ok(TimeZone::try_from_str_with_provider(s, P)?),
        None => type_err("a time zone is a string"),
    }
}

fn bag(v: &Value) -> R<Map<String, Value>> {
    match v.get("bag") {
        Some(Value::Object(m)) => Ok(m.clone()),
        _ => type_err("expected a property bag"),
    }
}

fn field<T: TryFrom<i128>>(b: &Map<String, Value>, key: &str) -> R<Option<T>> {
    match b.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => int(v).map(Some),
    }
}

fn calendar_fields(b: &Map<String, Value>) -> R<CalendarFields> {
    Ok(CalendarFields {
        year: field(b, "year")?,
        month: field(b, "month")?,
        month_code: match b.get("monthCode").and_then(Value::as_str) {
            Some(s) => Some(MonthCode::try_from_utf8(s.as_bytes())?),
            None => None,
        },
        day: field(b, "day")?,
        era: match b.get("era").and_then(Value::as_str) {
            Some(s) => Some(s.parse().map_err(|_| Error::Range(format!("{s:?} is not an era")))?),
            None => None,
        },
        era_year: field(b, "eraYear")?,
    })
}

fn year_month_fields(b: &Map<String, Value>) -> R<YearMonthCalendarFields> {
    let c = calendar_fields(b)?;
    Ok(YearMonthCalendarFields {
        year: c.year,
        month: c.month,
        month_code: c.month_code,
        era: c.era,
        era_year: c.era_year,
    })
}

fn partial_time(b: &Map<String, Value>) -> R<PartialTime> {
    Ok(PartialTime {
        hour: field(b, "hour")?,
        minute: field(b, "minute")?,
        second: field(b, "second")?,
        millisecond: field(b, "millisecond")?,
        microsecond: field(b, "microsecond")?,
        nanosecond: field(b, "nanosecond")?,
    })
}

fn partial_duration(b: &Map<String, Value>) -> R<PartialDuration> {
    Ok(PartialDuration {
        years: field(b, "years")?,
        months: field(b, "months")?,
        weeks: field(b, "weeks")?,
        days: field(b, "days")?,
        hours: field(b, "hours")?,
        minutes: field(b, "minutes")?,
        seconds: field(b, "seconds")?,
        milliseconds: field(b, "milliseconds")?,
        microseconds: field(b, "microseconds")?,
        nanoseconds: field(b, "nanoseconds")?,
    })
}

fn offset_field(b: &Map<String, Value>) -> R<Option<UtcOffset>> {
    match b.get("offset").and_then(Value::as_str) {
        Some(s) => Ok(Some(UtcOffset::from_utf8(s.as_bytes())?)),
        None => Ok(None),
    }
}

/// The kind and string of a Temporal object, or the string to parse.
fn kind_str(v: &Value) -> (Option<&str>, Option<&str>) {
    (v.get("k").and_then(Value::as_str), v.get("s").or_else(|| v.get("str")).and_then(Value::as_str))
}

// ---- Values as temporal.js keeps them.

fn date_of(v: &Value) -> R<PlainDate> {
    Ok(PlainDate::from_utf8(v.as_str().unwrap_or_default().as_bytes())?)
}

fn time_of(v: &Value) -> R<PlainTime> {
    Ok(PlainTime::from_utf8(v.as_str().unwrap_or_default().as_bytes())?)
}

fn date_time_of(v: &Value) -> R<PlainDateTime> {
    Ok(PlainDateTime::from_utf8(v.as_str().unwrap_or_default().as_bytes())?)
}

fn year_month_of(v: &Value) -> R<PlainYearMonth> {
    Ok(PlainYearMonth::from_utf8(v.as_str().unwrap_or_default().as_bytes())?)
}

fn month_day_of(v: &Value) -> R<PlainMonthDay> {
    Ok(PlainMonthDay::from_utf8(v.as_str().unwrap_or_default().as_bytes())?)
}

fn duration_of(v: &Value) -> R<Duration> {
    Ok(Duration::from_utf8(v.as_str().unwrap_or_default().as_bytes())?)
}

fn instant_of(v: &Value) -> R<Instant> {
    Ok(Instant::try_new(nanos(v)?)?)
}

/// "nanoseconds zone calendar".
fn zdt_of(v: &Value) -> R<ZonedDateTime> {
    let s = v.as_str().unwrap_or_default();
    let mut parts = s.splitn(3, ' ');
    let (Some(ns), Some(z), Some(c)) = (parts.next(), parts.next(), parts.next()) else {
        return type_err("not a ZonedDateTime");
    };
    let ns: i128 = ns.parse().map_err(|_| Error::Type("not a ZonedDateTime".into()))?;
    Ok(ZonedDateTime::try_new_with_provider(
        ns,
        TimeZone::try_from_str_with_provider(z, P)?,
        Calendar::from_str(c)?,
        P,
    )?)
}

// ---- ToTemporal…: from an object, a string or a bag.

fn to_date(v: &Value, opts: &Map<String, Value>) -> R<PlainDate> {
    match kind_str(v) {
        (Some("PlainDate"), Some(s)) => date_of(&json!(s)),
        (Some("PlainDateTime"), Some(s)) => Ok(date_time_of(&json!(s))?.to_plain_date()),
        (Some("ZonedDateTime"), Some(s)) => Ok(zdt_of(&json!(s))?.to_plain_date()),
        (None, Some(s)) => {
            overflow(opts)?;
            date_of(&json!(s))
        }
        _ => {
            let b = bag(v)?;
            let partial = PartialDate {
                calendar_fields: calendar_fields(&b)?,
                calendar: calendar(b.get("calendar").unwrap_or(&Value::Null))?,
            };
            Ok(PlainDate::from_partial(partial, overflow(opts)?)?)
        }
    }
}

fn to_time(v: &Value, opts: &Map<String, Value>) -> R<PlainTime> {
    match kind_str(v) {
        (Some("PlainTime"), Some(s)) => time_of(&json!(s)),
        (Some("PlainDateTime"), Some(s)) => Ok(date_time_of(&json!(s))?.to_plain_time()),
        (Some("ZonedDateTime"), Some(s)) => Ok(zdt_of(&json!(s))?.to_plain_time()),
        (None, Some(s)) => {
            overflow(opts)?;
            time_of(&json!(s))
        }
        _ => Ok(PlainTime::from_partial(partial_time(&bag(v)?)?, overflow(opts)?)?),
    }
}

fn to_date_time(v: &Value, opts: &Map<String, Value>) -> R<PlainDateTime> {
    match kind_str(v) {
        (Some("PlainDateTime"), Some(s)) => date_time_of(&json!(s)),
        (Some("PlainDate"), Some(s)) => Ok(date_of(&json!(s))?.to_plain_date_time(None)?),
        (Some("ZonedDateTime"), Some(s)) => Ok(zdt_of(&json!(s))?.to_plain_date_time()),
        (None, Some(s)) => {
            overflow(opts)?;
            date_time_of(&json!(s))
        }
        _ => {
            let b = bag(v)?;
            let partial = PartialDateTime {
                fields: DateTimeFields { calendar_fields: calendar_fields(&b)?, time: partial_time(&b)? },
                calendar: calendar(b.get("calendar").unwrap_or(&Value::Null))?,
            };
            Ok(PlainDateTime::from_partial(partial, overflow(opts)?)?)
        }
    }
}

fn to_zdt(v: &Value, opts: &Map<String, Value>) -> R<ZonedDateTime> {
    match kind_str(v) {
        (Some("ZonedDateTime"), Some(s)) => zdt_of(&json!(s)),
        (None, Some(s)) => {
            let z = ZonedDateTime::from_utf8_with_provider(
                s.as_bytes(),
                disambiguation(opts)?.unwrap_or(Disambiguation::Compatible),
                offset_option(opts)?.unwrap_or(OffsetDisambiguation::Reject),
                P,
            )?;
            overflow(opts)?;
            Ok(z)
        }
        _ => {
            let b = bag(v)?;
            let timezone = match b.get("timeZone") {
                Some(z) if !z.is_null() => Some(zone(z)?),
                _ => return type_err("timeZone is required"),
            };
            let partial = PartialZonedDateTime {
                fields: ZonedDateTimeFields {
                    calendar_fields: calendar_fields(&b)?,
                    time: partial_time(&b)?,
                    offset: offset_field(&b)?,
                },
                timezone,
                calendar: calendar(b.get("calendar").unwrap_or(&Value::Null))?,
            };
            Ok(ZonedDateTime::from_partial_with_provider(
                partial,
                overflow(opts)?,
                disambiguation(opts)?,
                offset_option(opts)?,
                P,
            )?)
        }
    }
}

fn to_instant(v: &Value) -> R<Instant> {
    match kind_str(v) {
        (Some("Instant"), Some(s)) => instant_of(&json!(s)),
        (Some("ZonedDateTime"), Some(s)) => Ok(zdt_of(&json!(s))?.to_instant()),
        (None, Some(s)) => Ok(Instant::from_utf8(s.as_bytes())?),
        _ => type_err("expected an Instant or a string"),
    }
}

fn to_duration(v: &Value) -> R<Duration> {
    match kind_str(v) {
        (Some("Duration"), Some(s)) | (None, Some(s)) => duration_of(&json!(s)),
        _ => Ok(Duration::from_partial_duration(partial_duration(&bag(v)?)?)?),
    }
}

fn to_year_month(v: &Value, opts: &Map<String, Value>) -> R<PlainYearMonth> {
    match kind_str(v) {
        (Some("PlainYearMonth"), Some(s)) => year_month_of(&json!(s)),
        (None, Some(s)) => {
            overflow(opts)?;
            year_month_of(&json!(s))
        }
        _ => {
            let b = bag(v)?;
            let partial = PartialYearMonth {
                calendar_fields: year_month_fields(&b)?,
                calendar: calendar(b.get("calendar").unwrap_or(&Value::Null))?,
            };
            Ok(PlainYearMonth::from_partial(partial, overflow(opts)?)?)
        }
    }
}

fn to_month_day(v: &Value, opts: &Map<String, Value>) -> R<PlainMonthDay> {
    match kind_str(v) {
        (Some("PlainMonthDay"), Some(s)) => month_day_of(&json!(s)),
        (None, Some(s)) => {
            overflow(opts)?;
            month_day_of(&json!(s))
        }
        _ => {
            let b = bag(v)?;
            let partial = PartialDate {
                calendar_fields: calendar_fields(&b)?,
                calendar: calendar(b.get("calendar").unwrap_or(&Value::Null))?,
            };
            Ok(PlainMonthDay::from_partial(partial, overflow(opts)?)?)
        }
    }
}

// ---- Options.

fn opt_str<'a>(o: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    o.get(key).and_then(Value::as_str)
}

fn parse<T: FromStr>(o: &Map<String, Value>, key: &str) -> R<Option<T>> {
    match opt_str(o, key) {
        None => Ok(None),
        Some(s) => s.parse().map(Some).map_err(|_| Error::Range(format!("{s:?} is not a valid {key}"))),
    }
}

fn overflow(o: &Map<String, Value>) -> R<Option<Overflow>> {
    parse(o, "overflow")
}

fn disambiguation(o: &Map<String, Value>) -> R<Option<Disambiguation>> {
    parse(o, "disambiguation")
}

fn offset_option(o: &Map<String, Value>) -> R<Option<OffsetDisambiguation>> {
    parse(o, "offset")
}

fn unit(v: Option<&Value>) -> R<Option<Unit>> {
    match v.and_then(Value::as_str) {
        None => Ok(None),
        Some(s) => s.parse().map(Some).map_err(|_| Error::Range(format!("{s:?} is not a unit"))),
    }
}

fn increment(o: &Map<String, Value>) -> R<Option<RoundingIncrement>> {
    match o.get("roundingIncrement") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let n = v.as_f64().unwrap_or(f64::NAN);
            if !n.is_finite() || n < 1.0 || n > 1e9 {
                return range_err("roundingIncrement is out of range");
            }
            Ok(Some(RoundingIncrement::try_new(n.trunc() as u32)?))
        }
    }
}

fn rounding_mode(o: &Map<String, Value>) -> R<Option<RoundingMode>> {
    match opt_str(o, "roundingMode") {
        None => Ok(None),
        Some(s) => Ok(Some(RoundingMode::from_str(s)?)),
    }
}

fn difference(o: &Map<String, Value>) -> R<DifferenceSettings> {
    let mut s = DifferenceSettings::default();
    s.largest_unit = unit(o.get("largestUnit"))?;
    s.smallest_unit = unit(o.get("smallestUnit"))?;
    s.rounding_mode = rounding_mode(o)?;
    s.increment = increment(o)?;
    Ok(s)
}

fn rounding(o: &Map<String, Value>) -> R<RoundingOptions> {
    let mut r = RoundingOptions::default();
    r.largest_unit = unit(o.get("largestUnit"))?;
    r.smallest_unit = unit(o.get("smallestUnit"))?;
    r.rounding_mode = rounding_mode(o)?;
    r.increment = increment(o)?;
    Ok(r)
}

fn relative_to(o: &Map<String, Value>) -> R<Option<RelativeTo>> {
    match o.get("relativeTo") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => match kind_str(v) {
            (Some("ZonedDateTime"), _) => Ok(Some(RelativeTo::ZonedDateTime(to_zdt(v, &Map::new())?))),
            (Some(_), _) => Ok(Some(RelativeTo::PlainDate(to_date(v, &Map::new())?))),
            (None, Some(s)) => {
                // A string with a zone is a ZonedDateTime; without, a date.
                if s.contains('[') && !s.trim_start_matches(|c| c != '[').starts_with("[u-ca") {
                    Ok(Some(RelativeTo::ZonedDateTime(to_zdt(v, &Map::new())?)))
                } else {
                    Ok(Some(RelativeTo::PlainDate(to_date(v, &Map::new())?)))
                }
            }
            _ => {
                let b = bag(v)?;
                if b.get("timeZone").is_some_and(|z| !z.is_null()) {
                    Ok(Some(RelativeTo::ZonedDateTime(to_zdt(v, &Map::new())?)))
                } else {
                    Ok(Some(RelativeTo::PlainDate(to_date(v, &Map::new())?)))
                }
            }
        },
    }
}

fn to_string_options(o: &Map<String, Value>) -> R<ToStringRoundingOptions> {
    let precision = match o.get("fractionalSecondDigits") {
        None | Some(Value::Null) => Precision::Auto,
        Some(Value::String(s)) if s == "auto" => Precision::Auto,
        Some(v) => {
            let n = v.as_f64().unwrap_or(f64::NAN);
            if !(0.0..10.0).contains(&n.floor()) {
                return range_err("fractionalSecondDigits is 0 to 9 or \"auto\"");
            }
            Precision::Digit(n.floor() as u8)
        }
    };
    Ok(ToStringRoundingOptions {
        precision,
        smallest_unit: unit(o.get("smallestUnit"))?,
        rounding_mode: rounding_mode(o)?,
    })
}

fn display_calendar(o: &Map<String, Value>) -> R<DisplayCalendar> {
    Ok(parse(o, "calendarName")?.unwrap_or(DisplayCalendar::Auto))
}

fn display_offset(o: &Map<String, Value>) -> R<DisplayOffset> {
    Ok(parse(o, "offset")?.unwrap_or(DisplayOffset::Auto))
}

fn display_time_zone(o: &Map<String, Value>) -> R<DisplayTimeZone> {
    Ok(parse(o, "timeZoneName")?.unwrap_or(DisplayTimeZone::Auto))
}

// ---- Results: each value's string and fields.

macro_rules! date_fields {
    ($d:expr, $f:expr) => {{
        let d = $d;
        let f: &mut Map<String, Value> = $f;
        f.insert("calendarId".into(), json!(d.calendar().identifier()));
        f.insert("year".into(), json!(d.year()));
        f.insert("month".into(), json!(d.month()));
        f.insert("monthCode".into(), json!(d.month_code().as_str()));
        f.insert("day".into(), json!(d.day()));
        f.insert("dayOfWeek".into(), json!(d.day_of_week()));
        f.insert("dayOfYear".into(), json!(d.day_of_year()));
        f.insert("weekOfYear".into(), json!(d.week_of_year()));
        f.insert("yearOfWeek".into(), json!(d.year_of_week()));
        f.insert("daysInWeek".into(), json!(d.days_in_week()));
        f.insert("daysInMonth".into(), json!(d.days_in_month()));
        f.insert("daysInYear".into(), json!(d.days_in_year()));
        f.insert("monthsInYear".into(), json!(d.months_in_year()));
        f.insert("inLeapYear".into(), json!(d.in_leap_year()));
        f.insert("era".into(), json!(d.era().map(|e| e.to_string())));
        f.insert("eraYear".into(), json!(d.era_year()));
    }};
}

macro_rules! time_fields {
    ($t:expr, $f:expr) => {{
        let t = $t;
        let f: &mut Map<String, Value> = $f;
        f.insert("hour".into(), json!(t.hour()));
        f.insert("minute".into(), json!(t.minute()));
        f.insert("second".into(), json!(t.second()));
        f.insert("millisecond".into(), json!(t.millisecond()));
        f.insert("microsecond".into(), json!(t.microsecond()));
        f.insert("nanosecond".into(), json!(t.nanosecond()));
    }};
}

fn value(kind: &str, s: String, f: Map<String, Value>) -> Value {
    if want() { json!({"k": kind, "s": s, "f": f}) } else { json!({"k": kind, "s": s}) }
}

fn plain_date(d: &PlainDate) -> Value {
    let mut f = Map::new();
    if want() {
        date_fields!(d, &mut f);
    }
    value("PlainDate", d.to_ixdtf_string(DisplayCalendar::Always), f)
}

fn plain_time(t: &PlainTime) -> R<Value> {
    let mut f = Map::new();
    if want() {
        time_fields!(t, &mut f);
    }
    Ok(value("PlainTime", t.to_ixdtf_string(ToStringRoundingOptions::default())?, f))
}

fn plain_date_time(d: &PlainDateTime) -> R<Value> {
    let mut f = Map::new();
    if want() {
        date_fields!(d, &mut f);
        time_fields!(d, &mut f);
    }
    Ok(value(
        "PlainDateTime",
        d.to_ixdtf_string(ToStringRoundingOptions::default(), DisplayCalendar::Always)?,
        f,
    ))
}

fn zdt(z: &ZonedDateTime) -> R<Value> {
    let mut f = Map::new();
    let zone = z.time_zone().identifier_with_provider(P)?;
    let ns = z.epoch_nanoseconds().as_i128();
    if want() {
        date_fields!(z, &mut f);
        time_fields!(z, &mut f);
        f.insert("timeZoneId".into(), json!(zone));
        f.insert("offset".into(), json!(z.offset()));
        f.insert("offsetNanoseconds".into(), json!(z.offset_nanoseconds()));
        f.insert("epochMilliseconds".into(), json!(z.epoch_milliseconds()));
        f.insert("epochNanoseconds".into(), json!(ns.to_string()));
    }
    Ok(value("ZonedDateTime", format!("{ns} {zone} {}", z.calendar().identifier()), f))
}

fn instant(i: &Instant) -> Value {
    let ns = i.epoch_nanoseconds().as_i128();
    let mut f = Map::new();
    f.insert("epochMilliseconds".into(), json!(i.epoch_milliseconds()));
    f.insert("epochNanoseconds".into(), json!(ns.to_string()));
    value("Instant", ns.to_string(), f)
}

fn duration(d: &Duration) -> Value {
    let mut f = Map::new();
    for (k, v) in [
        ("years", d.years() as f64),
        ("months", d.months() as f64),
        ("weeks", d.weeks() as f64),
        ("days", d.days() as f64),
        ("hours", d.hours() as f64),
        ("minutes", d.minutes() as f64),
        ("seconds", d.seconds() as f64),
        ("milliseconds", d.milliseconds() as f64),
        ("microseconds", d.microseconds() as f64),
        ("nanoseconds", d.nanoseconds() as f64),
    ] {
        f.insert(k.into(), json!(v));
    }
    f.insert("sign".into(), json!(d.sign() as i8));
    f.insert("blank".into(), json!(d.is_zero()));
    let s = d.as_temporal_string(ToStringRoundingOptions::default()).unwrap_or_default();
    value("Duration", s, f)
}

fn year_month(ym: &PlainYearMonth) -> Value {
    let mut f = Map::new();
    f.insert("calendarId".into(), json!(ym.calendar().identifier()));
    f.insert("year".into(), json!(ym.year()));
    f.insert("month".into(), json!(ym.month()));
    f.insert("monthCode".into(), json!(ym.month_code().as_str()));
    f.insert("daysInMonth".into(), json!(ym.days_in_month()));
    f.insert("daysInYear".into(), json!(ym.days_in_year()));
    f.insert("monthsInYear".into(), json!(ym.months_in_year()));
    f.insert("inLeapYear".into(), json!(ym.in_leap_year()));
    f.insert("era".into(), json!(ym.era().map(|e| e.to_string())));
    f.insert("eraYear".into(), json!(ym.era_year()));
    value("PlainYearMonth", ym.to_ixdtf_string(DisplayCalendar::Always), f)
}

fn month_day(md: &PlainMonthDay) -> Value {
    let mut f = Map::new();
    f.insert("calendarId".into(), json!(md.calendar().identifier()));
    f.insert("monthCode".into(), json!(md.month_code().as_str()));
    f.insert("day".into(), json!(md.day()));
    value("PlainMonthDay", md.to_ixdtf_string(DisplayCalendar::Always), f)
}
