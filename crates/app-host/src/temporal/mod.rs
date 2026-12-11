//! `Temporal` for apps, on [temporal_rs](https://github.com/boa-dev/temporal)
//! (Boa's implementation of the TC39 proposal), made the first time an app
//! touches it, as `Intl` is (see `crate::intl`).
//!
//! The split:
//!
//! - `temporal.js` has the classes, the property bags and the options, and
//!   keeps each value as a string: an ISO 8601 string with its calendar for the
//!   plain types and durations, epoch nanoseconds for an Instant, and
//!   "nanoseconds zone calendar" for a ZonedDateTime.
//! - `call(op, args)` here parses the strings, does the work in temporal_rs and
//!   answers with JSON: each value as its string plus every field, so the
//!   getters need no call of their own.
//!
//! Time zones come from the tzdb that's built in (jiff's, which `crate::intl`
//! uses too), never `/usr/share/zoneinfo`. The default zone is the same as
//! Intl's: `TZ`, else the device's, else UTC.

mod ops;
mod zones;

use rquickjs::{Ctx, Exception, Function, Object, Value};

/// The native object `temporal.js` is given, and the classes it makes from it.
pub fn create<'js>(ctx: &Ctx<'js>) -> rquickjs::Result<Value<'js>> {
    let native = Object::new(ctx.clone())?;
    native.set(
        "call",
        Function::new(ctx.clone(), |ctx: Ctx<'_>, op: String, args: String| -> rquickjs::Result<String> {
            match ops::call(&op, &args) {
                Ok(v) => Ok(v.to_string()),
                Err(ops::Error::Type(m)) => Err(Exception::throw_type(&ctx, &m)),
                Err(ops::Error::Range(m)) => Err(Exception::throw_range(&ctx, &m)),
            }
        })?,
    )?;
    let make: Function = ctx.eval(include_str!("temporal.js"))?;
    make.call((native,))
}

#[cfg(test)]
mod tests {
    use super::ops::call;

    #[test]
    fn dates_add_and_print() {
        let d = call("PlainDate.from", r#"[{"str":"2026-01-31"},{}]"#).unwrap();
        let s = d["s"].as_str().unwrap().to_string();
        let r = call("PlainDate.add", &format!(r#"[{s:?},{{"str":"P1M"}},{{}}]"#)).unwrap();
        assert!(r.get("f").is_none(), "fields only when asked for");
        assert_eq!(call("fields", &format!("[{r}]")).unwrap()["day"], 28);
        let t = call("PlainDate.toString", &format!(r#"[{:?},{{}}]"#, r["s"].as_str().unwrap())).unwrap();
        assert_eq!(t, "2026-02-28");
    }

    #[test]
    fn zones_come_from_the_built_in_tzdb() {
        let z = call("ZonedDateTime.from", r#"[{"str":"2026-07-01T12:00[Europe/Paris]"},{}]"#).unwrap();
        assert_eq!(call("fields", &format!("[{z}]")).unwrap()["offset"], "+02:00");
        assert!(call("ZonedDateTime.from", r#"[{"str":"2026-07-01T12:00[Mars/Olympus]"},{}]"#).is_err());
    }
}
