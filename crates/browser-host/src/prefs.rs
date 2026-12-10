//! The Servo preferences browser-host runs with: Servo's defaults, with changes
//! given by name (`--pref` for the benchmark, and `BROWSER_HOST_PREFS`, a JSON
//! object, for trying one on a device without a rebuild).

use serde_json::Value;
use servo::Preferences;

/// Servo's preferences with `overrides` (name, value) on top, then those in
/// `BROWSER_HOST_PREFS`.
pub fn preferences(overrides: &[(String, Value)]) -> Result<Preferences, String> {
    let mut all = serde_json::to_value(Preferences::default()).map_err(|e| e.to_string())?;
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
    fn overrides_go_on_top_of_servos_defaults() {
        let p = preferences(&[("layout_threads".into(), json!(1))]).unwrap();
        assert_eq!(p.layout_threads, 1);
        assert_eq!(p.session_history_max_length, Preferences::default().session_history_max_length);
        assert!(preferences(&[("no_such_pref".into(), json!(1))]).is_err());
        assert!(preferences(&[("layout_threads".into(), json!("many"))]).is_err());
    }
}
