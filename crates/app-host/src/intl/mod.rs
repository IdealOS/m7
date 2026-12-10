//! `Intl`, on ICU4X, installed lazily.
//!
//! QuickJS has no `Intl`. The prelude defines `globalThis.Intl` as a getter; the
//! first touch calls `__host.intl()`, which builds the native side here (one object
//! of functions) and evaluates `intl.js`, the ECMA-402 classes, on top of it. An
//! app that never touches `Intl` (or `toLocaleString`, or `localeCompare`) never
//! runs any of this: ICU4X's data is baked into the binary as statics, so it costs
//! nothing until a formatter reads it.
//!
//! Like `__host`, the native side takes and gives strings and numbers only. A
//! formatter is named by its key, the JSON `[kind, locale, options]` that
//! `intl.js` made from its resolved options; the first call with a key builds the
//! ICU4X formatter and caches it, so a JS object holds no native resource and
//! garbage collection needs no finalizers.
//!
//! The default locale is the process's `LC_ALL` / `LC_MESSAGES` / `LANG` (en-US
//! without one); the default time zone is `TZ` (which session sets from the
//! `time.zone` setting) or else the device's. Both are read at first touch, like
//! `TZ` itself, which only changes for processes started after the setting does.
//! Time zone rules come from jiff's bundled tzdb, never the system's zoneinfo
//! ([`zones`]): older Pi images have none, and the current one's
//! `/usr/share/zoneinfo/Europe` is a symlink to `posix/Europe`, which jiff's
//! zoneinfo reader takes for a file, so it finds no `Europe/Paris` there.

mod formatters;
mod parts;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use rquickjs::{Ctx, Exception, Function, Object, Value};

pub use formatters::Formatter;

const INTL_JS: &str = include_str!("intl.js");

/// Most formatters kept: past this the cache starts again (an app making
/// formatters from changing options shouldn't grow without bound).
const MAX_CACHED: usize = 256;

/// The time zone database Intl uses: jiff's bundled copy, the same everywhere.
pub fn zones() -> &'static jiff::tz::TimeZoneDatabase {
    static DB: std::sync::OnceLock<jiff::tz::TimeZoneDatabase> = std::sync::OnceLock::new();
    DB.get_or_init(jiff::tz::TimeZoneDatabase::bundled)
}

/// The formatters made so far, by key.
#[derive(Default)]
pub struct Cache {
    formatters: HashMap<String, Formatter>,
}

impl Cache {
    /// The formatter for `key`, made on first use.
    pub fn get(&mut self, key: &str) -> Result<&Formatter, String> {
        if !self.formatters.contains_key(key) {
            let made = Formatter::from_key(key)?;
            if self.formatters.len() >= MAX_CACHED {
                self.formatters.clear();
            }
            self.formatters.insert(key.to_owned(), made);
        }
        Ok(&self.formatters[key])
    }
}

/// The locale and time zone a formatter gets when its options name none.
pub fn defaults() -> (String, String) {
    (default_locale(), default_time_zone())
}

fn default_locale() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .find(|v| !v.is_empty())
        .and_then(|v| posix_locale(&v))
        .unwrap_or_else(|| "en-US".into())
}

/// A POSIX locale (`de_DE.UTF-8@euro`) as a BCP 47 tag (`de-DE`); `None` for
/// `C`, `POSIX` and anything that doesn't parse.
pub fn posix_locale(v: &str) -> Option<String> {
    let base = v.split(['.', '@']).next()?.replace('_', "-");
    if base.is_empty() || base == "C" || base == "POSIX" {
        return None;
    }
    canonical_locale(&base)
}

fn default_time_zone() -> String {
    if let Ok(tz) = std::env::var("TZ") {
        let tz = tz.trim_start_matches(':');
        if let Some(name) = canonical_zone(tz) {
            return name;
        }
    }
    // The device's own (/etc/localtime), by name, looked up in the bundled copy.
    jiff::tz::TimeZone::try_system()
        .ok()
        .and_then(|z| z.iana_name().and_then(canonical_zone))
        .unwrap_or_else(|| "UTC".into())
}

/// `tag` canonicalized (`EN-us` → `en-US`), or `None` if it isn't a locale.
pub fn canonical_locale(tag: &str) -> Option<String> {
    icu_locale_core::Locale::try_from_str(tag).ok().map(|l| l.to_string())
}

/// `zone` as its canonical IANA name if jiff's tzdb knows it (`utc` → `UTC`).
pub fn canonical_zone(zone: &str) -> Option<String> {
    let z = zones().get(zone).ok()?;
    Some(z.iana_name().unwrap_or(zone).to_owned())
}

/// Build the native side and evaluate `intl.js` on it: what the prelude's
/// `Intl` getter gets back (`{Intl, ...helpers}`).
pub fn create<'js>(ctx: &Ctx<'js>) -> rquickjs::Result<Value<'js>> {
    let cache = Rc::new(RefCell::new(Cache::default()));
    let native = Object::new(ctx.clone())?;

    native.set(
        "defaults",
        Function::new(ctx.clone(), || {
            let (locale, zone) = defaults();
            serde_json::json!({"locale": locale, "timeZone": zone}).to_string()
        })?,
    )?;
    native.set(
        "canonicalLocale",
        Function::new(ctx.clone(), |tag: String| canonical_locale(&tag).unwrap_or_default())?,
    )?;
    native.set(
        "canonicalZone",
        Function::new(ctx.clone(), |zone: String| canonical_zone(&zone).unwrap_or_default())?,
    )?;

    // format(key, ...) → string; parts(key, ...) → JSON [{type, value}].
    let c = cache.clone();
    native.set(
        "format",
        Function::new(ctx.clone(), move |ctx: Ctx<'_>, key: String, a: Value<'_>, b: Value<'_>| {
            let mut cache = c.borrow_mut();
            let f = cache.get(&key).map_err(|e| Exception::throw_range(&ctx, &e))?;
            f.format(&arg(&a), &arg(&b), false).map_err(|e| Exception::throw_range(&ctx, &e))
        })?,
    )?;
    let c = cache.clone();
    native.set(
        "parts",
        Function::new(ctx.clone(), move |ctx: Ctx<'_>, key: String, a: Value<'_>, b: Value<'_>| {
            let mut cache = c.borrow_mut();
            let f = cache.get(&key).map_err(|e| Exception::throw_range(&ctx, &e))?;
            f.format(&arg(&a), &arg(&b), true).map_err(|e| Exception::throw_range(&ctx, &e))
        })?,
    )?;
    let c = cache.clone();
    native.set(
        "compare",
        Function::new(ctx.clone(), move |ctx: Ctx<'_>, key: String, a: String, b: String| {
            let mut cache = c.borrow_mut();
            let f = cache.get(&key).map_err(|e| Exception::throw_range(&ctx, &e))?;
            f.compare(&a, &b).map_err(|e| Exception::throw_range(&ctx, &e))
        })?,
    )?;
    let c = cache;
    native.set(
        "categories",
        Function::new(ctx.clone(), move |ctx: Ctx<'_>, key: String| {
            let mut cache = c.borrow_mut();
            let f = cache.get(&key).map_err(|e| Exception::throw_range(&ctx, &e))?;
            f.categories().map_err(|e| Exception::throw_range(&ctx, &e))
        })?,
    )?;

    let build: Function = ctx.eval(INTL_JS)?;
    build.call((native,))
}

/// A format argument as text: numbers as JS would print them, strings as is.
fn arg(v: &Value<'_>) -> String {
    if let Some(s) = v.as_string() {
        return s.to_string().unwrap_or_default();
    }
    if let Some(n) = v.as_number() {
        return n.to_string();
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_locales_become_tags() {
        assert_eq!(posix_locale("de_DE.UTF-8").as_deref(), Some("de-DE"));
        assert_eq!(posix_locale("ja_JP"), Some("ja-JP".into()));
        assert_eq!(posix_locale("C.UTF-8"), None);
        assert_eq!(posix_locale("POSIX"), None);
    }

    #[test]
    fn zones_are_canonical() {
        assert_eq!(canonical_zone("Europe/Paris").as_deref(), Some("Europe/Paris"));
        assert_eq!(canonical_zone("Not/AZone"), None);
    }
}
