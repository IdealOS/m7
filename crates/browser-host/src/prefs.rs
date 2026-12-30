//! The Servo preferences browser-host runs with: Servo's defaults but for
//! [`PAST_PAGES`], with changes given by name (`--pref` for the benchmark, and
//! `BROWSER_HOST_PREFS`, a JSON object, for trying one on a device without a rebuild).

use serde_json::Value;
use servo::Preferences;

/// How many pages back (and forward) a view keeps in memory, to show again at once;
/// going further loads the page again. Servo's default is 20, and the pages of one
/// window added up: three news sites, one after another, held 705 MB on a Pi 4, near
/// the limit of 750 ([`crate::budget`]), and about 600 MB with one kept.
const PAST_PAGES: i64 = 1;

/// Servo's preferences with [`PAST_PAGES`], `overrides` (name, value) on top, then
/// those in `BROWSER_HOST_PREFS`.
pub fn preferences(overrides: &[(String, Value)]) -> Result<Preferences, String> {
    let defaults = Preferences { session_history_max_length: PAST_PAGES, ..Preferences::default() };
    let mut all = serde_json::to_value(defaults).map_err(|e| e.to_string())?;
    let map = all.as_object_mut().ok_or("preferences aren't an object")?;
    let mut set = |name: &str, value: Value| -> Result<(), String> {
        match map.get_mut(name) {
            Some(slot) => {
                *slot = value;
                Ok(())
            }
            None => Err(format!("Servo has no preference {name:?}")),
        }
    };
    for (name, value) in overrides {
        set(name, value.clone())?;
    }
    if let Ok(env) = std::env::var("BROWSER_HOST_PREFS") {
        let env: serde_json::Map<String, Value> =
            serde_json::from_str(&env).map_err(|e| format!("BROWSER_HOST_PREFS: {e}"))?;
        for (name, value) in env {
            set(&name, value)?;
        }
    }
    serde_json::from_value(all).map_err(|e| format!("preferences: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn overrides_go_on_top_of_the_defaults() {
        let p = preferences(&[("layout_threads".into(), json!(1))]).unwrap();
        assert_eq!(p.layout_threads, 1);
        assert_eq!(p.session_history_max_length, PAST_PAGES);
        assert_eq!(p.dom_webgpu_enabled, Preferences::default().dom_webgpu_enabled);
        let more = preferences(&[("session_history_max_length".into(), json!(5))]).unwrap();
        assert_eq!(more.session_history_max_length, 5);
        assert!(preferences(&[("no_such_pref".into(), json!(1))]).is_err());
        assert!(preferences(&[("layout_threads".into(), json!("many"))]).is_err());
    }
}
